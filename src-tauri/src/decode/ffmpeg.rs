use std::ffi::OsString;
use std::path::{Component, Path};
use std::sync::atomic::AtomicBool;

use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

use super::subprocess::decode_via_subprocess;

fn anchor_ffmpeg_path(path: &Path) -> OsString {
    let bytes = path.as_os_str().as_encoded_bytes();
    let needs_anchor = bytes.starts_with(b"-") || bytes.contains(&b':');
    if needs_anchor && matches!(path.components().next(), Some(Component::Normal(_))) {
        let mut anchored = OsString::from("./");
        anchored.push(path.as_os_str());
        anchored
    } else {
        path.as_os_str().to_os_string()
    }
}

fn build_ffmpeg_args(input: &Path, output: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-v"),
        OsString::from("error"),
        OsString::from("-nostdin"),
        OsString::from("-y"),
        OsString::from("-protocol_whitelist"),
        OsString::from("file"),
        OsString::from("-i"),
        anchor_ffmpeg_path(input),
        OsString::from("-vn"),
        OsString::from("-map"),
        OsString::from("0:a:0"),
        OsString::from("-c:a"),
        OsString::from("pcm_f32le"),
        anchor_ffmpeg_path(output),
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
                OsString::from("-protocol_whitelist"),
                OsString::from("file"),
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

    #[test]
    fn ffmpeg_args_anchor_relative_dash_and_protocol_paths_without_breaking_absolute_paths() {
        let dash_args = build_ffmpeg_args(Path::new("-leading.mp4"), Path::new("-out.wav"));
        assert_eq!(dash_args[4], OsString::from("-protocol_whitelist"));
        assert_eq!(dash_args[5], OsString::from("file"));
        assert_eq!(dash_args[6], OsString::from("-i"));
        assert_eq!(dash_args[7], OsString::from("./-leading.mp4"));
        assert_eq!(dash_args[13], OsString::from("./-out.wav"));

        let proto_args = build_ffmpeg_args(
            Path::new("http://example.com/track.mp4"),
            Path::new("concat:a.wav|b.wav"),
        );
        assert_eq!(
            proto_args[7],
            OsString::from("./http://example.com/track.mp4")
        );
        assert_eq!(proto_args[13], OsString::from("./concat:a.wav|b.wav"));

        let already_anchored = build_ffmpeg_args(Path::new("./-safe.mp4"), Path::new("plain.wav"));
        assert_eq!(already_anchored[7], OsString::from("./-safe.mp4"));
        assert_eq!(already_anchored[13], OsString::from("plain.wav"));

        let unix_abs_colon = build_ffmpeg_args(
            Path::new("/tmp/track:v2.mp4"),
            Path::new("/tmp/out:final.wav"),
        );
        assert_eq!(unix_abs_colon[7], OsString::from("/tmp/track:v2.mp4"));
        assert_eq!(unix_abs_colon[13], OsString::from("/tmp/out:final.wav"));

        #[cfg(windows)]
        {
            let win_abs = build_ffmpeg_args(
                Path::new(r"C:\Users\demo\track.mp4"),
                Path::new(r"C:\Temp\out.wav"),
            );
            assert_eq!(win_abs[7], OsString::from(r"C:\Users\demo\track.mp4"));
            assert_eq!(win_abs[13], OsString::from(r"C:\Temp\out.wav"));
        }
    }
}
