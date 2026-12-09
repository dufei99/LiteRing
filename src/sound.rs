//! 系统提示音：从 `%WINDIR%\Media` 里挑 `.wav`，用 winmm 的 `PlaySoundW` 异步播放。
//!
//! 直接声明外部函数而不是引入 `windows` crate 的音频模块，保持体积不变。

use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

/// 异步播放（不阻塞 UI 线程）；`SND_NODEFAULT` 保证文件无效时也不会退回系统默认音。
const SND_ASYNC: u32 = 0x0001;
const SND_NODEFAULT: u32 = 0x0002;
const SND_FILENAME: u32 = 0x0002_0000;

#[link(name = "winmm")]
extern "system" {
    fn PlaySoundW(psz_sound: *const u16, hmod: isize, fdw_sound: u32) -> i32;
}

fn media_dir() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"))
        .join("Media")
}

/// 列出系统媒体目录里的 wav 文件名（已排序），作为可选音效。
pub fn list() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(media_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.to_ascii_lowercase().ends_with(".wav"))
                .collect()
        })
        .unwrap_or_default();
    names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    names
}

/// 播放一个音效文件（只要文件名，自动补全 `%WINDIR%\Media\`）。
pub fn play(name: &str) {
    if name.is_empty() {
        return;
    }
    let path = media_dir().join(name);
    if !path.exists() {
        return;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        PlaySoundW(
            wide.as_ptr(),
            0,
            SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
        );
    }
}
