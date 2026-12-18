//! 每段听写独占一个管道。正常收尾或主进程退出都会关闭写端，让子进程恢复输出。
use super::cue_player::StartCue;
use coreaudio_sys::*;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Off,
    Duck,
    #[default]
    #[serde(alias = "pause")]
    Mute,
}

pub(crate) struct PlaybackGuard {
    end: mpsc::UnboundedSender<()>,
    worker: tauri::async_runtime::JoinHandle<()>,
}

impl PlaybackGuard {
    pub(crate) fn cancel_pending(&self) {
        // 已经静音时保持至录音尾帧排空，尚未静音时立即取消。
        let _ = self.end.send(());
    }

    pub(crate) async fn restore(self) {
        drop(self.end);
        match tokio::time::timeout(Duration::from_secs(2), self.worker).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("[dictation-media] 恢复任务失败：{error}"),
            Err(_) => eprintln!("[dictation-media] 等待音量恢复超时"),
        }
    }
}

const HELPER: &str = "--sayit-dictation-output";

async fn wait_for_cue(cue: StartCue, end: &mut mpsc::UnboundedReceiver<()>) -> bool {
    tokio::select! {
        biased;
        _ = end.recv() => false,
        _ = async {
            // 设备失联时输出回调可能停止；正常播放只由最后一帧的实际输出时间决定。
            match tokio::time::timeout(cue.duration + Duration::from_secs(1), cue.done).await {
                Ok(Ok(at)) => tokio::time::sleep_until(at.into()).await,
                Ok(Err(_)) => eprintln!("[dictation-media] 开始音未能播放"),
                Err(_) => eprintln!("[dictation-media] 开始音输出超时"),
            }
        } => true,
    }
}

pub(crate) fn begin(
    mode: Mode,
    cue: Option<StartCue>,
) -> Option<(
    PlaybackGuard,
    impl std::future::Future<Output = Result<(), String>>,
)> {
    if mode == Mode::Off {
        return None;
    }
    let timeout = cue.as_ref().map_or(Duration::ZERO, |c| c.duration) + Duration::from_secs(4);
    let (confirmed, ready) = oneshot::channel();
    let (sender, mut end) = mpsc::unbounded_channel();
    let worker = tauri::async_runtime::spawn(async move {
        if let Some(cue) = cue {
            if !wait_for_cue(cue, &mut end).await {
                return;
            }
        }
        let result = tauri::async_runtime::spawn_blocking(move || {
            static CONTROL: Mutex<()> = Mutex::new(());
            let _control = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            if end.try_recv() == Err(mpsc::error::TryRecvError::Empty) {
                if let Err(e) = control_session(mode, end, confirmed) {
                    eprintln!("[dictation-media] 控制失败：{e}");
                }
            }
        })
        .await;
        if let Err(error) = result {
            eprintln!("[dictation-media] 控制任务失败：{error}");
        }
    });
    let guard = PlaybackGuard {
        end: sender,
        worker,
    };
    Some((guard, async move {
        match tokio::time::timeout(timeout, ready).await {
            Ok(Ok(())) => Ok(()),
            _ => Err("无法确认静音或降音量，请检查输出设备，或将媒体处理设为「不处理」。".into()),
        }
    }))
}

fn control_session(
    mode: Mode,
    mut end: mpsc::UnboundedReceiver<()>,
    confirmed: oneshot::Sender<()>,
) -> std::io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg(HELPER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().expect("piped stdin");
    // 子进程就绪时听写可能已经结束，此时不再修改音量。
    let result = (|| -> std::io::Result<()> {
        let mut ready = [0];
        let mut output = child.stdout.take().expect("piped stdout");
        if output.read(&mut ready)? == 1
            && ready == *b"?"
            && end.try_recv() == Err(mpsc::error::TryRecvError::Empty)
        {
            pipe.write_all(if mode == Mode::Duck { b"D" } else { b"M" })?;
            // ? 只代表进程已启动，! 才表示设备已回读确认。
            output.read_exact(&mut ready)?;
            if ready == *b"!" && confirmed.send(()).is_ok() {
                while end.blocking_recv().is_some() {}
            }
        }
        Ok(())
    })();
    drop(pipe);
    let status = child.wait()?;
    if !status.success() {
        return Err(std::io::Error::other(format!("控制进程退出：{status}")));
    }
    result
}

// 仅在独立进程内运行，不初始化桌面、热键或音频输入。
pub(crate) fn run_volume_helper() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(HELPER)) {
        return false;
    }
    let mut output = std::io::stdout().lock();
    if output.write_all(b"?").and_then(|_| output.flush()).is_err() {
        return true;
    }
    let mut input = std::io::stdin().lock();
    let mut byte = [0];
    if input.read_exact(&mut byte).is_err() {
        return true;
    }
    let mode = match byte[0] {
        b'M' => Mode::Mute,
        b'D' => Mode::Duck,
        _ => return true,
    };
    if let Err(e) = control_output(mode, input, || {
        if let Err(e) = output.write_all(b"!").and_then(|_| output.flush()) {
            eprintln!("[dictation-media] 发送确认失败：{e}");
        }
    }) {
        eprintln!("[dictation-media] 输出设备控制失败：{e}");
    }
    true
}

fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

// 这里只访问四字节的 AudioObjectID、UInt32 静音位和 Float32 音量。
fn read(device: u32, property: &AudioObjectPropertyAddress) -> Result<u32, i32> {
    let mut value = 0u32;
    let mut size = 4;
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            property,
            0,
            std::ptr::null(),
            &mut size,
            std::ptr::addr_of_mut!(value).cast(),
        )
    };
    if status == 0 {
        Ok(value)
    } else {
        Err(status)
    }
}

fn write(device: u32, property: &AudioObjectPropertyAddress, value: u32) -> Result<(), i32> {
    let status = unsafe {
        AudioObjectSetPropertyData(
            device,
            property,
            0,
            std::ptr::null(),
            4,
            std::ptr::addr_of!(value).cast(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(status)
    }
}

// CoreAudio 异步提交写入。先等到设备回报实际档位，快速取消时也不能漏掉迟到的静音。
fn wait_for_change(
    mut read_value: impl FnMut() -> Result<u32, i32>,
    before: u32,
) -> Result<u32, i32> {
    for _ in 0..40 {
        let value = read_value()?;
        if value != before {
            return Ok(value);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    read_value()
}

// CPAL 的 macOS 时间戳只估算一个回调缓冲区，另计设备报告的输出延迟和安全偏移。
pub(super) fn output_latency(rate: u32) -> Duration {
    let Ok(device) = default_output() else {
        return Duration::ZERO;
    };
    let frames = [
        kAudioDevicePropertyLatency,
        kAudioDevicePropertySafetyOffset,
    ]
    .into_iter()
    .filter_map(|selector| read(device, &address(selector, kAudioObjectPropertyScopeOutput)).ok())
    .map(u64::from)
    .sum::<u64>();
    Duration::from_secs_f64(frames as f64 / rate as f64)
}

fn default_output() -> Result<u32, i32> {
    read(
        kAudioObjectSystemObject,
        &address(
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
        ),
    )
}

fn control_output(mode: Mode, input: impl Read, confirm: impl FnOnce()) -> Result<(), i32> {
    let device = default_output()?;
    let output = |selector| address(selector, kAudioObjectPropertyScopeOutput);
    control_device(
        mode,
        input,
        |selector| read(device, &output(selector)),
        |selector, value| write(device, &output(selector), value),
        confirm,
    )
}

// VirtualMainVolume 同时支持主音量和分声道设备。
const VOLUME: u32 = u32::from_be_bytes(*b"vmvc");
const MUTE: u32 = kAudioDevicePropertyMute;

fn control_device(
    mode: Mode,
    mut input: impl Read,
    read_value: impl Fn(u32) -> Result<u32, i32>,
    write_value: impl Fn(u32, u32) -> Result<(), i32>,
    confirm: impl FnOnce(),
) -> Result<(), i32> {
    let muted = read_value(MUTE);
    if matches!(muted, Ok(v) if v != 0) {
        confirm();
        return Ok(());
    }
    if mode == Mode::Mute && muted.is_ok() && write_value(MUTE, 1).is_ok() {
        // CoreAudio 接受写入不代表设备已静音。未生效时用主音量归零，收尾仍需撤销迟到的静音。
        let observed = wait_for_change(|| read_value(MUTE), 0);
        let result = if observed == Ok(1) {
            confirm();
            wait_for_end(&mut input);
            Ok(())
        } else {
            eprintln!("[dictation-media] 静音未确认 {observed:?}，改用主音量");
            // 优先撤销未确认的请求，避免结束时解除用户手动设置的静音。
            let cancel = write_value(MUTE, 0);
            let volume = control_volume(mode, &mut input, &read_value, &write_value, confirm);
            match cancel {
                Ok(()) => return volume,
                Err(error) => eprintln!("[dictation-media] 撤销静音请求失败：{error}"),
            }
            volume
        };
        if read_value(MUTE)? == 1 {
            write_value(MUTE, 0)?;
            wait_for_change(|| read_value(MUTE), 1)?;
        }
        return result;
    }
    control_volume(mode, &mut input, &read_value, &write_value, confirm)
}

fn control_volume(
    mode: Mode,
    input: &mut impl Read,
    read_value: impl Fn(u32) -> Result<u32, i32>,
    write_value: impl Fn(u32, u32) -> Result<(), i32>,
    confirm: impl FnOnce(),
) -> Result<(), i32> {
    let before = read_value(VOLUME)?;
    let target = reduced_volume(mode, f32::from_bits(before));
    if target.to_bits() == before {
        confirm();
        return Ok(());
    }
    write_value(VOLUME, target.to_bits())?;
    // 蓝牙等设备可能把目标值舍入到相邻档位。
    let observed = wait_for_change(|| read_value(VOLUME), before);
    let applied = observed.unwrap_or_else(|e| {
        eprintln!("[dictation-media] 读取设备实际音量失败：{e}");
        target.to_bits()
    });
    if observed.is_ok()
        && (applied == 0
            || (mode == Mode::Duck && f32::from_bits(applied) < f32::from_bits(before)))
    {
        confirm();
        wait_for_end(input);
    } else {
        eprintln!(
            "[dictation-media] 设备未达到目标音量 {target}，实际 {}",
            f32::from_bits(applied)
        );
    }
    // 未确认且设备仍在原档位时也要撤回排队的写入，避免蓝牙设备稍后才降音量。
    let current = read_value(VOLUME)?;
    if (observed.is_err() || observed == Ok(before)) && current == before {
        return write_value(VOLUME, before);
    }
    if should_restore(current, applied, before, target.to_bits()) {
        write_value(VOLUME, before)?;
        wait_for_change(|| read_value(VOLUME), current)?;
    }
    Ok(())
}

fn wait_for_end(input: &mut impl Read) {
    if let Err(e) = input.read(&mut [0]) {
        eprintln!("[dictation-media] 控制管道中断：{e}");
    }
}

fn reduced_volume(mode: Mode, volume: f32) -> f32 {
    if mode == Mode::Duck {
        volume * 0.1
    } else {
        0.0
    }
}

fn should_restore(current: u32, applied: u32, before: u32, target: u32) -> bool {
    current != before && (current == applied || current == target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cue_waits_for_output_and_can_be_cancelled() {
        let (stop, mut end) = mpsc::unbounded_channel();
        let (tx, done) = tokio::sync::oneshot::channel();
        let duration = Duration::from_millis(20);
        let at = std::time::Instant::now() + duration;
        tx.send(at).unwrap();
        assert!(wait_for_cue(StartCue { done, duration }, &mut end).await);
        assert!(std::time::Instant::now() >= at);

        let (tx, done) = tokio::sync::oneshot::channel();
        tx.send(std::time::Instant::now()).unwrap();
        stop.send(()).unwrap();
        assert!(!wait_for_cue(StartCue { done, duration }, &mut end).await);
    }

    #[tokio::test]
    async fn failed_cue_releases_media_control() {
        let (_stop, mut end) = mpsc::unbounded_channel();
        let (tx, done) = tokio::sync::oneshot::channel();
        drop(tx);
        let cue = StartCue {
            done,
            duration: Duration::from_secs(5),
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(100), wait_for_cue(cue, &mut end))
                .await
                .unwrap()
        );
    }

    #[test]
    fn ignored_mute_falls_back_to_zero_then_restores() {
        use std::cell::{Cell, RefCell};
        let volume = Cell::new(0.65f32.to_bits());
        let writes = RefCell::new(Vec::new());
        control_device(
            serde_json::from_str(r#""pause""#).unwrap(),
            std::io::empty(),
            |key| Ok(if key == MUTE { 0 } else { volume.get() }),
            |key, value| {
                if key == VOLUME {
                    writes.borrow_mut().push(f32::from_bits(value));
                    volume.set(value);
                }
                Ok(())
            },
            || assert_eq!(volume.get(), 0),
        )
        .unwrap();
        assert_eq!(*writes.borrow(), [0.0, 0.65]);
    }

    #[test]
    fn restores_late_mute_after_failed_cancel() {
        use std::cell::Cell;
        let muted = Cell::new(0);
        let volume = Cell::new(0.5f32.to_bits());
        control_device(
            Mode::Mute,
            std::io::empty(),
            |key| {
                Ok(if key == MUTE {
                    muted.get()
                } else {
                    volume.get()
                })
            },
            |key, value| {
                if key == VOLUME {
                    volume.set(value);
                    muted.set(1);
                } else if value == 0 {
                    if muted.get() == 0 {
                        return Err(-1);
                    }
                    muted.set(0);
                }
                Ok(())
            },
            || assert_eq!(volume.get(), 0),
        )
        .unwrap();
        assert_eq!(muted.get(), 0);
        assert_eq!(volume.get(), 0.5f32.to_bits());
    }

    #[test]
    fn confirms_only_after_device_reports_reduced_volume() {
        use std::cell::Cell;
        let volume = Cell::new(0.8f32.to_bits());
        let confirmed = Cell::new(false);
        control_device(
            Mode::Duck,
            std::io::empty(),
            |key| Ok(if key == MUTE { 0 } else { volume.get() }),
            |_, value| {
                volume.set(value);
                Ok(())
            },
            || {
                assert!(f32::from_bits(volume.get()) < 0.8);
                confirmed.set(true);
            },
        )
        .unwrap();
        assert!(confirmed.get());
        assert_eq!(volume.get(), 0.8f32.to_bits());
    }

    #[test]
    fn unchanged_output_does_not_enable_recording() {
        let queued = std::cell::Cell::new(None);
        control_device(
            Mode::Mute,
            std::io::empty(),
            |key| {
                if key == MUTE {
                    Err(-1)
                } else {
                    Ok(0.8f32.to_bits())
                }
            },
            |_, value| {
                queued.set(Some(value));
                Ok(())
            },
            || panic!("音量未变化时不能开始录音"),
        )
        .unwrap();
        assert_eq!(queued.get(), Some(0.8f32.to_bits()));
    }

    #[test]
    fn delayed_output_does_not_look_like_manual_restore() {
        let mut values = [0, 0, 1].into_iter();
        assert_eq!(wait_for_change(|| Ok(values.next().unwrap()), 0), Ok(1));
    }

    #[test]
    fn preserves_manual_changes_and_restores_device_rounded_volume() {
        let before = 0.75f32;
        let target = reduced_volume(Mode::Duck, before);
        assert_eq!(target, 0.075);
        assert_eq!(reduced_volume(Mode::Mute, before), 0.0);
        let applied = 0.08f32.to_bits();
        assert!(should_restore(
            applied,
            applied,
            before.to_bits(),
            target.to_bits()
        ));
        assert!(!should_restore(
            0.5f32.to_bits(),
            applied,
            before.to_bits(),
            target.to_bits()
        ));
    }
}
