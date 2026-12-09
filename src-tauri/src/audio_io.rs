pub use crate::decode::decode_audio_file;
pub use seamforge_core::audio_io::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::{CrossfadeCurve, render_seamless_loop};
    use std::f64::consts::PI;
    use std::path::{Path, PathBuf};

    fn temp_wav_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "seamforge_tauri_decode_{}_{}_{}.wav",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ))
    }

    #[test]
    fn exported_and_tagged_wavs_decode_cleanly_across_formats_and_odd_mono_24bit() {
        let sr = 48_000u32;
        let frames = 4800usize;
        let left: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 330.0 * i as f64 / sr as f64).sin() as f32 * 0.7)
            .collect();
        let right: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 550.0 * i as f64 / sr as f64).cos() as f32 * 0.6)
            .collect();
        let channels = vec![left, right];

        for (format, tol, tag) in [
            (WavFormat::Pcm16, 2.0e-4f32, "pcm16"),
            (WavFormat::Pcm24, 5.0e-6f32, "pcm24"),
            (WavFormat::Float32, 1.0e-6f32, "f32"),
        ] {
            let path = temp_wav_path(tag);
            export_wav(&path, &channels, sr, format).expect("export should succeed");
            append_wav_loop_metadata(&path, sr, 240, (frames - 240) as u64)
                .expect("append loop metadata");
            let decoded = decode_audio_file(&path).expect("decode should succeed");
            let _ = std::fs::remove_file(&path);

            assert_eq!(decoded.sample_rate, sr);
            assert_eq!(decoded.channels.len(), 2);
            assert_eq!(decoded.frame_count(), frames);

            let mut max_err = 0.0f32;
            for (dec, src) in decoded.channels.iter().zip(&channels) {
                for (&a, &b) in dec.iter().zip(src) {
                    max_err = max_err.max((a - b).abs());
                }
            }
            assert!(
                max_err <= tol,
                "decode roundtrip error {max_err} exceeded tolerance {tol} for {tag}"
            );
        }

        let odd_frames = 101usize;
        let mono: Vec<f32> = (0..odd_frames)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / 44_100.0).sin() as f32 * 0.5)
            .collect();
        let odd_path = temp_wav_path("odd_mono24");
        export_wav(&odd_path, &[mono], 44_100, WavFormat::Pcm24).expect("export odd mono 24-bit");
        append_wav_loop_metadata(&odd_path, 44_100, 10, 91).expect("append on odd data chunk");
        let decoded_odd = decode_audio_file(&odd_path).expect("decode odd mono 24-bit tagged wav");
        let _ = std::fs::remove_file(&odd_path);
        assert_eq!(decoded_odd.sample_rate, 44_100);
        assert_eq!(decoded_odd.channels.len(), 1);
        assert_eq!(decoded_odd.frame_count(), odd_frames);

        let active = AudioData {
            channels: channels.clone(),
            sample_rate: sr,
            duration: frames as f64 / sr as f64,
            file_name: "theme.wav".to_string(),
            file_path: "theme.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };
        let rendered = render_seamless_loop(
            &active.channels,
            sr,
            0.02,
            0.08,
            10.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("render loop");
        let split_base = temp_wav_path("split-seamless");
        let split_res = export_loop_audio(
            &split_base,
            Some(&active),
            Some(&rendered),
            WavFormat::Float32,
            ExportMode::SplitIntroLoop,
        )
        .expect("split export");
        assert_eq!(split_res.files.len(), 2);
        for file_str in &split_res.files {
            let p = Path::new(file_str);
            let dec = decode_audio_file(p).expect("decode split export");
            let _ = std::fs::remove_file(p);
            assert_eq!(dec.sample_rate, sr);
        }
    }
}
