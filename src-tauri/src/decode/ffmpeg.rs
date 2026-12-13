use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;

use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

use super::subprocess::{
    DECODE_SUBPROCESS_TIMEOUT, TempDecodedWav, next_temp_wav_path, run_command_with_timeout,
};

fn build_ffmpeg_args(input: &Path, output: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-v"),
        OsString::from("error"),
        OsString::from("-nostdin"),
        OsString::from("-y"),
        OsString::from("-i"),
        input.as_os_str().to_os_string(),
        OsString::from("-vn"),
        OsString::from("-map"),
        OsString::from("0:a:0"),
        OsString::from("-c:a"),
        OsString::from("pcm_f32le"),
        output.as_os_str().to_os_string(),
    ]
}

pub(super) fn decode_with_system_ffmpeg(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<AudioData, AppError> {
    let tmp_wav = TempDecodedWav::new(next_temp_wav_path("ffmpeg"));

    let mut cmd = Command::new("ffmpeg");
    cmd.args(build_ffmpeg_args(path, tmp_wav.path()));

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = run_command_with_timeout(&mut cmd, "ffmpeg", DECODE_SUBPROCESS_TIMEOUT, cancel)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Decode(format!(
            "ffmpeg failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }

    super::decode_temp_wav_as(tmp_wav.path(), path, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_args_extract_first_audio_stream_as_float32_pcm() {
        let input = Path::new("/tmp/clip with spaces.mp4");
        let output = Path::new("/tmp/seamforge_ffmpeg.wav");
        let args = build_ffmpeg_args(input, output);
        assert_eq!(
            args,
            vec![
                OsString::from("-v"),
                OsString::from("error"),
                OsString::from("-nostdin"),
                OsString::from("-y"),
                OsString::from("-i"),
                OsString::from("/tmp/clip with spaces.mp4"),
                OsString::from("-vn"),
                OsString::from("-map"),
                OsString::from("0:a:0"),
                OsString::from("-c:a"),
                OsString::from("pcm_f32le"),
                OsString::from("/tmp/seamforge_ffmpeg.wav"),
            ]
        );
    }
}
