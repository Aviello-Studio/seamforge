use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

use super::subprocess::decode_via_subprocess;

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
    decode_via_subprocess("ffmpeg", "ffmpeg", path, build_ffmpeg_args, cancel)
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
