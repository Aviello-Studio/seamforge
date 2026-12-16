mod export;
mod riff_meta;
#[cfg(test)]
mod tests;
mod wav_encode;

use serde::{Deserialize, Serialize};

pub use export::{
    derive_split_export_names, derive_split_export_paths, export_loop_audio, export_loop_bytes,
};
pub use riff_meta::{append_wav_loop_metadata, append_wav_loop_metadata_bytes};
pub use wav_encode::{export_wav, export_wav_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WavFormat {
    Pcm16,
    Pcm24,
    Float32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportMode {
    #[default]
    LoopOnly,
    TaggedWav,
    SplitIntroLoop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub files: Vec<String>,
    pub loop_start_sample: u64,
    pub loop_length_samples: u64,
    pub sample_rate: u32,
}
