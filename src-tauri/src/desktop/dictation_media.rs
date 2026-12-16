//! 每段听写独占一个管道。正常收尾或主进程退出都会关闭写端，让子进程恢复播放。
use coreaudio_sys::*;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Off,
    Duck,
    #[default]
    Mute,
    Pause,
}

pub(crate) struct PlaybackGuard {
    _end: mpsc::Sender<()>,
}

const HELPER: &str = "--sayit-dictation-output";

pub(crate) fn begin(mode: Mode) -> Option<PlaybackGuard> {
    if mode == Mode::Off {
        return None;
    }
    let (sender, end) = mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("dictation-media".into())
        .spawn(move || {
            // 必须等上一次恢复完再读设备原值。播放器授权可能阻塞，不能在听写线程上等。
            static CONTROL: Mutex<()> = Mutex::new(());
            let _control = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            if end.try_recv() == Err(mpsc::TryRecvError::Empty) {
                if let Err(e) = control_session(mode, end) {
                    eprintln!("[dictation-media] 控制失败：{e}");
                }
            }
        });
    match worker {
        Ok(_) => Some(PlaybackGuard { _end: sender }),
        Err(e) => {
            eprintln!("[dictation-media] 启动失败：{e}");
            None
        }
    }
}

fn control_session(mode: Mode, end: mpsc::Receiver<()>) -> std::io::Result<()> {
    let mut command = if mode == Mode::Pause {
        let mut script = Command::new("/usr/bin/osascript");
        script.args(["-l", "JavaScript", "-e", include_str!("dictation_pause.js")]);
        script
    } else {
        let mut helper = Command::new(std::env::current_exe()?);
        helper.arg(HELPER);
        helper
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().expect("piped stdin");
    // 首次自动化授权可能跨越整段听写。子进程准备好才发一次执行许可。
    let result = (|| -> std::io::Result<()> {
        let mut ready = [0];
        if child
            .stdout
            .take()
            .expect("piped stdout")
            .read(&mut ready)?
            == 1
            && ready == *b"?"
            && end.try_recv() == Err(mpsc::TryRecvError::Empty)
        {
            pipe.write_all(if mode == Mode::Duck { b"D" } else { b"M" })?;
            let _ = end.recv();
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
    if let Err(e) = control_output(mode, input) {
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

fn control_output(mode: Mode, mut input: impl Read) -> Result<(), i32> {
    let device = read(
        kAudioObjectSystemObject,
        &address(
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
        ),
    )?;
    let mute = address(kAudioDevicePropertyMute, kAudioObjectPropertyScopeOutput);
    let muted = read(device, &mute);
    if matches!(muted, Ok(v) if v != 0) {
        return Ok(());
    }
    // 硬件静音位独立于音量。只撤销本次设置的静音，不覆盖用户调过的音量。
    if mode == Mode::Mute && muted.is_ok() && write(device, &mute, 1).is_ok() {
        let observed = wait_for_change(|| read(device, &mute), 0);
        wait_for_end(&mut input);
        if read(device, &mute)? == 1 || observed == Ok(0) {
            write(device, &mute, 0)?;
            wait_for_change(|| read(device, &mute), 1)?;
        }
        return Ok(());
    }
    // AudioHardwareService.h 的 VirtualMainVolume 同时支持主音量和分声道设备。
    let volume = address(
        u32::from_be_bytes(*b"vmvc"),
        kAudioObjectPropertyScopeOutput,
    );
    let before = read(device, &volume)?;
    let target = reduced_volume(mode, f32::from_bits(before));
    if target.to_bits() == before {
        return Ok(());
    }
    write(device, &volume, target.to_bits())?;
    // 蓝牙等设备可能把目标值舍入到相邻档位。
    let applied = wait_for_change(|| read(device, &volume), before).unwrap_or_else(|e| {
        eprintln!("[dictation-media] 读取设备实际音量失败：{e}");
        target.to_bits()
    });
    wait_for_end(&mut input);
    let current = read(device, &volume)?;
    if should_restore(current, applied, before, target.to_bits()) {
        write(device, &volume, before)?;
        wait_for_change(|| read(device, &volume), current)?;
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
