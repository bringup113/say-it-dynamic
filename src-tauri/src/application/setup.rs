use crate::persistence::save_persisted_state_with_app_settings;
use crate::state::RuntimeState;
use serde::Serialize;
use tauri::{AppHandle, State};

pub(crate) const ONBOARDING_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetupCheckResult {
    id: String,
    status: String,
    title: String,
    message: String,
    action: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetupStatus {
    onboarding_version: u32,
    required_version: u32,
    complete: bool,
    checks: Vec<SetupCheckResult>,
}

fn check(
    id: &str,
    status: &str,
    title: &str,
    message: impl Into<String>,
    action: Option<&str>,
) -> SetupCheckResult {
    SetupCheckResult {
        id: id.into(),
        status: status.into(),
        title: title.into(),
        message: message.into(),
        action: action.map(str::to_string),
    }
}

fn microphone_check(_state: &RuntimeState) -> SetupCheckResult {
    use crate::i18n::{current, tr3, Locale};
    let title = tr3("麦克风", "麥克風", "Microphone");
    match crate::desktop::list_audio_devices() {
        Ok(devices) if !devices.inputs.is_empty() => {
            let count = devices.inputs.len();
            let ready = match current() {
                Locale::En => format!("{count} input device(s) detected"),
                Locale::ZhHant => format!("偵測到 {count} 個輸入裝置"),
                Locale::ZhHans => format!("检测到 {count} 个输入设备"),
            };
            #[cfg(target_os = "macos")]
            {
                use crate::macos_native::MicrophoneAuthorization;
                // 没有授权时设备照样列得出来，录到的却全是静音。
                return match crate::macos_native::microphone_authorization() {
                    MicrophoneAuthorization::Allowed => {
                        let input = super::dictation::preferred_mic_device(_state)
                            .and_then(|name| crate::desktop::prepare_backend_mic_input(&name));
                        match input {
                            Err(error) => check("microphone", "blocked", title, error, Some("audio")),
                            Ok(Some((_, _, true))) => check(
                                "microphone", "warning", title,
                                tr3("所选麦克风不可用，听写将使用默认设备", "所選麥克風無法使用，聽寫將使用預設裝置", "Selected microphone unavailable. Dictation will use the default input."),
                                Some("audio"),
                            ),
                            Ok(_) => check("microphone", "ready", title, ready, None),
                        }
                    }
                    MicrophoneAuthorization::Undetermined => check(
                        "microphone",
                        "warning",
                        title,
                        match current() {
                            Locale::En => format!("{ready}; macOS will ask for permission on first use"),
                            Locale::ZhHant => format!("{ready}，首次使用時系統會詢問是否允許"),
                            Locale::ZhHans => format!("{ready}，第一次使用时系统会询问是否允许"),
                        },
                        Some("privacy:microphone"),
                    ),
                    MicrophoneAuthorization::Denied => check(
                        "microphone",
                        "blocked",
                        title,
                        tr3(
                            "麦克风权限已被拒绝，需要在系统设置里允许",
                            "麥克風權限已被拒絕，需要在系統設定中允許",
                            "Microphone access was denied; allow it in System Settings",
                        ),
                        Some("privacy:microphone"),
                    ),
                    MicrophoneAuthorization::Restricted => check(
                        "microphone",
                        "blocked",
                        title,
                        tr3(
                            "麦克风被这台电脑的管理策略禁用",
                            "麥克風受到這台電腦的管理原則限制",
                            "Microphone access is restricted by device policy",
                        ),
                        None,
                    ),
                };
            }
            #[cfg(windows)]
            if crate::desktop::microphone_privacy_denied() {
                return check(
                    "microphone",
                    "blocked",
                    title,
                    tr3(
                        "麦克风访问已在系统隐私设置里关闭，需要打开",
                        "麥克風存取已在系統隱私權設定中關閉，請重新開啟",
                        "Microphone access is turned off in Windows Privacy Settings",
                    ),
                    Some("privacy:microphone"),
                );
            }
            #[cfg(not(target_os = "macos"))]
            check("microphone", "ready", title, ready, None)
        }
        Ok(_) => check(
            "microphone",
            "blocked",
            title,
            tr3("没有检测到输入设备", "未偵測到輸入裝置", "No input devices detected"),
            Some("audio"),
        ),
        Err(error) => check("microphone", "blocked", title, error, Some("audio")),
    }
}

fn permission_check(app: &AppHandle) -> SetupCheckResult {
    use crate::i18n::tr3;
    #[cfg(target_os = "macos")]
    {
        let title = tr3("辅助功能权限", "輔助使用權限", "Accessibility");
        let trusted = crate::macos_native::context_ocr_permissions(false).accessibility;
        if !trusted || !crate::macos_native::post_event_allowed() {
            return check("permissions", "blocked", title, repair_hint(),
                Some(if trusted { "privacy:accessibility" } else { "permissions" }));
        }
        crate::desktop::mouse_gesture::refresh_after_permission_change(app);
        return check(
            "permissions", "ready", title,
            tr3("已允许向其他软件输入文字", "已允許向其他軟體輸入文字", "Text input into other apps is allowed."),
            None,
        );
    }
    #[cfg(windows)]
    {
        let _ = app;
        check(
            "permissions",
            "ready",
            tr3("系统权限", "系統權限", "System Permissions"),
            tr3(
                "Windows 基础语音输入无需额外辅助功能授权",
                "Windows 基礎語音輸入無需額外輔助使用授權",
                "Basic dictation on Windows requires no extra accessibility permission",
            ),
            None,
        )
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = app;
        check(
            "permissions",
            "warning",
            tr3("系统权限", "系統權限", "System Permissions"),
            tr3("当前平台未纳入本阶段支持范围", "目前平台尚未納入支援範圍", "Current platform is not yet supported"),
            None,
        )
    }
}

#[cfg(target_os = "macos")]
fn repair_hint() -> &'static str {
    crate::i18n::tr3(
        "请在系统设置中允许说吧!，然后完全退出并重新打开。若开关已打开仍无效，请移除旧条目并重新添加「应用程序」里的说吧!。",
        "請在系統設定中允許說吧!，然後完全結束並重新開啟。若開關已開啟仍無效，請移除舊項目並重新加入「應用程式」裡的說吧!。",
        "Allow SayIt in System Settings, then quit and reopen it. If already enabled but ineffective, remove the old entry and add SayIt from Applications.",
    )
}

/// macOS 上用截图读取当前软件上下文，需要屏幕录制权限。
#[cfg(target_os = "macos")]
fn screen_recording_check(_state: &RuntimeState) -> Option<SetupCheckResult> {
    use crate::i18n::tr3;
    let title = tr3("屏幕录制权限", "螢幕錄製權限", "Screen Recording Permission");
    let granted = crate::macos_native::context_ocr_permissions(false).screen_recording;
    Some(if granted && crate::macos_native::capture_rejected() {
        let reason = tr3("系统显示已授权，但屏幕采集被拒绝。", "系統顯示已授權，但螢幕擷取遭拒。", "Screen capture was denied despite authorization. ");
        check("screenRecording", "blocked", title, format!("{reason}{}", repair_hint()), Some("privacy:screen-recording"))
    } else if granted {
        check(
            "screenRecording",
            "ready",
            title,
            tr3(
                "截图读取软件上下文所需的权限已授予",
                "螢幕截圖讀取應用程式脈絡所需的權限已授與",
                "Screen recording permission for app context is granted",
            ),
            None,
        )
    } else {
        check(
            "screenRecording",
            "warning",
            title,
            repair_hint(),
            Some("privacy:screen-recording"),
        )
    })
}

#[cfg(target_os = "macos")]
fn needs_input_monitoring(settings: &crate::state::DictationSettings) -> bool {
    settings.key_code == "CapsLock"
        || settings.extra_shortcuts.iter().any(|s| s.key_code == "CapsLock")
        || settings.profiles.iter().any(|p| p.enabled && p.key_code == "CapsLock")
}

#[cfg(target_os = "macos")]
fn input_monitoring_check(state: &RuntimeState) -> Option<SetupCheckResult> {
    let required = match state.dictation.lock() {
        Ok(settings) => needs_input_monitoring(&settings),
        Err(_) => return Some(check("inputMonitoring", "blocked", "Caps Lock", "读取快捷键设置失败", None)),
    };
    let granted = crate::macos_native::input_monitoring_granted();
    let listening = if required && granted && crate::hotkey::has_caps_lock_binding() {
        match crate::hotkey::refresh_keyboard_tap() {
            Ok(()) => true,
            Err(error) => {
                eprintln!("[hotkey] 检查 Caps Lock 监听失败：{error}");
                false
            }
        }
    } else {
        false
    };
    input_monitoring_result(required, granted, listening)
}

#[cfg(target_os = "macos")]
fn input_monitoring_result(required: bool, granted: bool, listening: bool) -> Option<SetupCheckResult> {
    use crate::i18n::tr3;
    let title = tr3("输入监控权限", "輸入監控權限", "Input Monitoring");
    if !granted {
        return required.then(|| check("inputMonitoring", "blocked", title,
            repair_hint(), Some("privacy:input-monitoring")));
    }
    if required && !listening {
        return Some(check("inputMonitoring", "blocked", title, tr3(
            "已授权，但 Caps Lock 监听未启动。请确认辅助功能权限并完全退出后重新打开。仍无效时，请移除旧授权条目并重新添加当前应用。",
            "已授權，但 Caps Lock 監聽未啟動。請確認輔助使用權限並完全結束後重新開啟。仍無效時，請移除舊授權項目並重新加入目前的應用程式。",
            "Access granted but Caps Lock is inactive. Check Accessibility, quit and reopen SayIt. If needed, remove the old entry and add the current app.",
        ), Some("privacy:input-monitoring")));
    }
    Some(check("inputMonitoring", "ready", title,
        tr3("输入监控已授权", "輸入監控已授權", "Input Monitoring is authorized."), None))
}

fn provider_check(state: &RuntimeState) -> SetupCheckResult {
    let (configured, incomplete) = state
        .providers
        .lock()
        .ok()
        .map(|settings| {
            settings
                .profiles
                .iter()
                .filter(|profile| {
                    profile.enabled
                        && profile
                            .capabilities
                            .iter()
                            .any(|capability| capability == "asr")
                        && (profile.kind != crate::providers::apple_speech::PROVIDER_KIND
                            || crate::providers::apple_speech::runtime_available())
                })
                .fold((0usize, 0usize), |(ready, incomplete), profile| {
                    if profile.kind == crate::providers::apple_speech::PROVIDER_KIND {
                        let status = crate::providers::apple_speech::status();
                        return if status.available {
                            (ready + 1, incomplete)
                        } else {
                            (ready, incomplete + 1)
                        };
                    }
                    let requires_key = profile.auth_kind == "api-key";
                    let has_key =
                        crate::providers::credential_store::key_for_profile(profile, "apiKey")
                            .and_then(|key| state.credentials.get(&key))
                            .is_ok_and(|value| value.is_some_and(|value| !value.trim().is_empty()));
                    if !requires_key || has_key || profile.kind.starts_with("plugin:") {
                        (ready + 1, incomplete)
                    } else {
                        (ready, incomplete + 1)
                    }
                })
        })
        .unwrap_or_default();
    let title = crate::i18n::tr3("识别能力", "語音辨識", "Speech Recognition");
    if configured > 0 {
        check(
            "provider",
            "ready",
            title,
            match crate::i18n::current() {
                crate::i18n::Locale::En => format!("{configured} enabled speech service(s) or local engine(s) detected"),
                crate::i18n::Locale::ZhHant => format!("偵測到 {configured} 個已啟用的語音辨識服務或本機引擎"),
                crate::i18n::Locale::ZhHans => format!("检测到 {configured} 个已启用的语音识别服务或本地引擎"),
            },
            None,
        )
    } else if incomplete > 0 {
        check(
            "provider",
            "blocked",
            title,
            match crate::i18n::current() {
                crate::i18n::Locale::En => format!("{incomplete} enabled service(s) found, but credentials are incomplete"),
                crate::i18n::Locale::ZhHant => format!("偵測到 {incomplete} 個已啟用服務，但驗證資訊尚未設定完成"),
                crate::i18n::Locale::ZhHans => format!("检测到 {incomplete} 个已启用服务，但认证信息尚未配置完整"),
            },
            Some("model"),
        )
    } else {
        check(
            "provider",
            "blocked",
            title,
            crate::i18n::tr3(
                "尚未启用语音识别服务或本地模型",
                "尚未啟用語音辨識服務或本機模型",
                "No speech recognition service or local model enabled",
            ),
            Some("model"),
        )
    }
}

fn shortcut_check(state: &RuntimeState) -> SetupCheckResult {
    use crate::i18n::{current, tr3, Locale};
    let title = tr3("主快捷键", "主快捷鍵", "Primary Shortcut");
    #[cfg(target_os = "macos")]
    if let Err(error) = crate::hotkey::refresh_keyboard_tap() {
        return check("shortcut", "blocked", title, error, Some("keys"));
    }
    match state.dictation.lock() {
        #[cfg(target_os = "macos")]
        Ok(settings) if !settings.key_code.trim().is_empty() && !crate::hotkey::dictation_shortcuts_registered() => check(
            "shortcut", "blocked", title,
            tr3("快捷键未注册成功。请检查权限和快捷键冲突后重启说吧!", "快捷鍵未註冊成功。請檢查權限和快捷鍵衝突後重新啟動說吧!", "Shortcut registration failed. Check permissions and shortcut conflicts, then restart SayIt."),
            Some("keys"),
        ),
        Ok(settings) if !settings.key_code.trim().is_empty() => check(
            "shortcut",
            "ready",
            title,
            match current() {
                Locale::En => format!("Set to {}", settings.key_code),
                Locale::ZhHant => format!("已設定 {}", settings.key_code),
                Locale::ZhHans => format!("已设置 {}", settings.key_code),
            },
            None,
        ),
        Ok(_) => check(
            "shortcut",
            "blocked",
            title,
            tr3(
                "语音输入的主快捷键尚未设置",
                "語音輸入的主快捷鍵尚未設定",
                "Primary dictation shortcut is not set",
            ),
            Some("keys"),
        ),
        Err(_) => check(
            "shortcut",
            "blocked",
            title,
            tr3("读取快捷键配置失败", "讀取快捷鍵設定失敗", "Failed to read shortcut configuration"),
            Some("keys"),
        ),
    }
}

fn collect(app: &AppHandle, state: &RuntimeState) -> Vec<SetupCheckResult> {
    let mut checks = vec![microphone_check(state)];
    // Windows 基础听写没有需要用户处理的授权步骤，不在首次引导里展示一条
    // “已通过”的技术性权限检查。macOS 和尚未正式支持的平台仍保留检查。
    #[cfg(not(windows))]
    checks.push(permission_check(app));
    #[cfg(windows)]
    let _ = app;
    #[cfg(target_os = "macos")]
    checks.extend(screen_recording_check(state).into_iter().chain(input_monitoring_check(state)));
    checks.push(provider_check(state));
    checks.push(shortcut_check(state));
    checks
}

fn persist_result(
    app: &AppHandle,
    state: &State<'_, RuntimeState>,
    result: &SetupCheckResult,
) -> Result<(), String> {
    let checked_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let entry = serde_json::json!({
        "version": ONBOARDING_VERSION,
        "checkedAt": checked_at,
        "result": result,
    });
    let (previous, next) = {
        let mut settings = state.app_settings.lock().map_err(|_| "应用配置锁失败")?;
        let previous = settings.setup_results.clone();
        if !settings.setup_results.is_object() {
            settings.setup_results = serde_json::json!({});
        }
        settings.setup_results[&result.id] = entry;
        (previous, settings.clone())
    };
    if let Err(err) = save_persisted_state_with_app_settings(app, state, Some(&next)) {
        if let Ok(mut settings) = state.app_settings.lock() {
            settings.setup_results = previous;
        }
        return Err(err);
    }
    Ok(())
}

// Windows 上体检会同步查询 WASAPI 音频设备；放到异步命令线程避免阻塞主窗口 UI。
// macOS 上权限检查会刷新键盘监听，保留原有调用方式。
#[cfg_attr(windows, tauri::command(async))]
#[cfg_attr(not(windows), tauri::command)]
pub(crate) fn get_setup_status(
    app: AppHandle,
    state: State<'_, RuntimeState>,
) -> Result<SetupStatus, String> {
    let onboarding_version = state
        .app_settings
        .lock()
        .map_err(|_| "应用配置锁失败")?
        .onboarding_version;
    let checks = collect(&app, &state);
    Ok(SetupStatus {
        onboarding_version,
        required_version: ONBOARDING_VERSION,
        complete: onboarding_version >= ONBOARDING_VERSION,
        checks,
    })
}

#[cfg_attr(windows, tauri::command(async))]
#[cfg_attr(not(windows), tauri::command)]
pub(crate) fn run_setup_check(
    app: AppHandle,
    id: String,
    state: State<'_, RuntimeState>,
) -> Result<SetupCheckResult, String> {
    let result = match id.as_str() {
        "microphone" => Ok(microphone_check(&state)),
        "permissions" => Ok(permission_check(&app)),
        #[cfg(target_os = "macos")]
        "screenRecording" => screen_recording_check(&state)
            .ok_or_else(|| "当前平台无需屏幕录制权限检查".to_string()),
        #[cfg(target_os = "macos")]
        "inputMonitoring" => input_monitoring_check(&state)
            .ok_or_else(|| "当前平台无需输入监控权限检查".to_string()),
        "provider" => Ok(provider_check(&state)),
        "shortcut" => Ok(shortcut_check(&state)),
        _ => Err(format!("未知体检项目：{id}")),
    }?;
    persist_result(&app, &state, &result)?;
    Ok(result)
}

#[tauri::command]
pub(crate) fn request_setup_permissions(
    app: AppHandle,
    state: State<'_, RuntimeState>,
) -> Result<SetupCheckResult, String> {
    #[cfg(target_os = "macos")]
    {
        let _ = crate::macos_native::prepare_accessibility_permission(true);
    }
    let result = permission_check(&app);
    persist_result(&app, &state, &result)?;
    Ok(result)
}

/// 这台电脑跑本地模型的条件。界面据此提示某个本地模型合不合适，只是参考，不拦着用户用。
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HardwareSummary {
    /// 独立显存最大的那块显卡；没有读到时为空。
    gpu_name: Option<String>,
    /// 显卡可用的内存。统一内存的 Mac 上是系统建议给显卡常驻的上限，不是独立显存。
    gpu_memory_mb: u64,
    /// 显卡现在还能用的内存（此刻的读数，随其他程序的占用变化）；读不到为 0。
    gpu_available_mb: u64,
    memory_mb: u64,
    /// 系统现在还能给新程序的内存（此刻的读数）；读不到为 0。
    memory_available_mb: u64,
    /// 显卡与处理器共用内存（Apple 芯片）。
    unified_memory: bool,
}

/// 显卡的本地显存现在还剩多少：系统给本进程的预算减去所有程序已占用的部分。
#[cfg(windows)]
fn free_video_memory_mb(adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter1) -> Option<u64> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{
        IDXGIAdapter3, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };

    let adapter = adapter.cast::<IDXGIAdapter3>().ok()?;
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
    Some(info.Budget.saturating_sub(info.CurrentUsage) / (1024 * 1024))
}

#[cfg(windows)]
fn hardware_summary() -> HardwareSummary {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut summary = HardwareSummary::default();
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut memory) }.is_ok() {
        summary.memory_mb = memory.ullTotalPhys / (1024 * 1024);
        summary.memory_available_mb = memory.ullAvailPhys / (1024 * 1024);
    }
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return summary;
    };
    let adapters = (0..).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok());
    for (adapter, description) in adapters
        .filter_map(|adapter| unsafe { adapter.GetDesc1() }.ok().map(|description| (adapter, description)))
    {
        let dedicated_mb = description.DedicatedVideoMemory as u64 / (1024 * 1024);
        let software = description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
        if software || dedicated_mb <= summary.gpu_memory_mb {
            continue;
        }
        let name = String::from_utf16_lossy(&description.Description);
        summary.gpu_name = Some(name.trim_end_matches(char::from(0)).trim().to_string());
        summary.gpu_memory_mb = dedicated_mb;
        summary.gpu_available_mb = free_video_memory_mb(&adapter).unwrap_or(0);
    }
    summary
}

#[cfg(target_os = "macos")]
fn hardware_summary() -> HardwareSummary {
    let hardware = crate::macos_native::hardware();
    HardwareSummary {
        gpu_name: hardware.gpu_name,
        gpu_memory_mb: hardware.gpu_working_set_bytes / (1024 * 1024),
        // 统一内存里显卡与处理器抢同一份内存，显卡现在能用的受空闲内存限制。
        gpu_available_mb: hardware
            .gpu_working_set_bytes
            .min(hardware.available_memory_bytes)
            / (1024 * 1024),
        memory_mb: hardware.memory_bytes / (1024 * 1024),
        memory_available_mb: hardware.available_memory_bytes / (1024 * 1024),
        unified_memory: hardware.unified_memory,
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn hardware_summary() -> HardwareSummary {
    HardwareSummary::default()
}

#[tauri::command(async)]
pub(crate) fn detect_hardware() -> HardwareSummary {
    hardware_summary()
}

#[cfg_attr(windows, tauri::command(async))]
#[cfg_attr(not(windows), tauri::command)]
pub(crate) fn complete_onboarding(
    app: AppHandle,
    state: State<'_, RuntimeState>,
) -> Result<SetupStatus, String> {
    let checks = collect(&app, &state);
    let (previous_version, previous_results, next) = {
        let mut settings = state.app_settings.lock().map_err(|_| "应用配置锁失败")?;
        let previous_version = settings.onboarding_version;
        let previous_results = settings.setup_results.clone();
        settings.onboarding_version = ONBOARDING_VERSION;
        if !settings.setup_results.is_object() {
            settings.setup_results = serde_json::json!({});
        }
        for result in &checks {
            settings.setup_results[&result.id] = serde_json::json!({
                "version": ONBOARDING_VERSION,
                "result": result,
            });
        }
        (previous_version, previous_results, settings.clone())
    };
    if let Err(err) = save_persisted_state_with_app_settings(&app, &state, Some(&next)) {
        if let Ok(mut settings) = state.app_settings.lock() {
            settings.onboarding_version = previous_version;
            settings.setup_results = previous_results;
        }
        return Err(err);
    }
    Ok(SetupStatus {
        onboarding_version: next.onboarding_version,
        required_version: ONBOARDING_VERSION,
        complete: next.onboarding_version >= ONBOARDING_VERSION,
        checks,
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn failed_registration_does_not_hide_input_monitoring() {
        let mut settings = crate::state::DictationSettings::default();
        settings.key_code = "F9".into();
        assert!(!needs_input_monitoring(&settings));
        assert!(input_monitoring_result(false, false, false).is_none());
        settings.extra_shortcuts.push(crate::state::ExtraDictationShortcut {
            key_code: "CapsLock".into(),
            ..Default::default()
        });
        let required = needs_input_monitoring(&settings);
        assert_eq!(input_monitoring_result(required, false, false).unwrap().status, "blocked");
        assert_eq!(input_monitoring_result(required, true, false).unwrap().status, "blocked");
        assert_eq!(input_monitoring_result(required, true, true).unwrap().status, "ready");
    }
}
