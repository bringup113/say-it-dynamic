//! 每段听写独占一个管道。正常收尾或主进程退出都会关闭写端，让子进程恢复输出。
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
    #[serde(alias = "pause")]
    Mute,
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
            // 必须等上一次恢复完再读设备原值。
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
    let mut child = Command::new(std::env::current_exe()?)
        .arg(HELPER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().expect("piped stdin");
    // 子进程就绪时听写可能已经结束，此时不再修改音量。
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

fn control_output(mode: Mode, input: impl Read) -> Result<(), i32> {
    let device = read(
        kAudioObjectSystemObject,
        &address(
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
        ),
    )?;
    let output = |selector| address(selector, kAudioObjectPropertyScopeOutput);
    control_device(
        mode,
        input,
        |selector| read(device, &output(selector)),
        |selector, value| write(device, &output(selector), value),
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
) -> Result<(), i32> {
    let muted = read_value(MUTE);
    if matches!(muted, Ok(v) if v != 0) {
        return Ok(());
    }
    if mode == Mode::Mute && muted.is_ok() && write_value(MUTE, 1).is_ok() {
        // CoreAudio 接受写入不代表设备已静音。未生效时用主音量归零，收尾仍需撤销迟到的静音。
        let observed = wait_for_change(|| read_value(MUTE), 0);
        let result = if observed == Ok(1) {
            wait_for_end(&mut input);
            Ok(())
        } else {
            eprintln!("[dictation-media] 静音未确认 {observed:?}，改用主音量");
            // 优先撤销未确认的请求，避免结束时解除用户手动设置的静音。
            let cancel = write_value(MUTE, 0);
            let volume = control_volume(mode, &mut input, &read_value, &write_value);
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
    control_volume(mode, &mut input, &read_value, &write_value)
}

fn control_volume(
    mode: Mode,
    input: &mut impl Read,
    read_value: impl Fn(u32) -> Result<u32, i32>,
    write_value: impl Fn(u32, u32) -> Result<(), i32>,
) -> Result<(), i32> {
    let before = read_value(VOLUME)?;
    let target = reduced_volume(mode, f32::from_bits(before));
    if target.to_bits() == before {
        return Ok(());
    }
    write_value(VOLUME, target.to_bits())?;
    // 蓝牙等设备可能把目标值舍入到相邻档位。
    let applied = wait_for_change(|| read_value(VOLUME), before).unwrap_or_else(|e| {
        eprintln!("[dictation-media] 读取设备实际音量失败：{e}");
        target.to_bits()
    });
    if applied == before || (mode == Mode::Mute && applied != 0) {
        eprintln!(
            "[dictation-media] 设备未达到目标音量 {target}，实际 {}",
            f32::from_bits(applied)
        );
    }
    wait_for_end(input);
    let current = read_value(VOLUME)?;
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
        )
        .unwrap();
        assert_eq!(muted.get(), 0);
        assert_eq!(volume.get(), 0.5f32.to_bits());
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
