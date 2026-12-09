pub mod defects;
pub mod genres;
pub mod primitives;
pub mod wav_io;

pub use defects::{PlantedDefect, generate_rendered_loop_fixture};
pub use primitives::{Biquad, DeterministicRng, ExpDecay, PhaseOsc, SchroederReverb, SineLut};
pub use wav_io::{DecodedWav, FixtureError, TempWav, WavEncoding, read_wav};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedRegime {
    Metered,
    ElasticRubato,
    BeatlessContinuous,
}

#[derive(Debug, Clone)]
pub struct ExpectedLoopRegion {
    pub start_sec: f64,
    pub end_sec: f64,
    pub period_sec: f64,
    pub bars: Option<u32>,
    pub tolerance_sec: f64,
}

#[derive(Debug, Clone)]
pub struct FixtureMetadata {
    pub id: &'static str,
    pub sample_rate: u32,
    pub channels: usize,
    pub duration_sec: f64,
    pub expected_regime: ExpectedRegime,
    pub planted_bpm: Option<f64>,
    pub bpm_tolerance: f64,
    pub allow_half_double_bpm: bool,
    pub planted_beats_per_bar: Option<u32>,
    pub planted_downbeat_sec: Option<f64>,
    pub tuning_a4_hz: f64,
    pub has_vocals: bool,
    pub sub_bass_present: bool,
    pub expected_loop_regions: Vec<ExpectedLoopRegion>,
    pub forbidden_cut_windows: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureSpec {
    Edm128BuildupDrop,
    Dnb174BreakSub,
    Phonk75HalfTime,
    Techno132Driving,
    PopVocalCenter115 { different_verses: bool },
    PopVocalWideDouble115,
    Rap92BeatAdlibs,
    Rock148LiveDrift,
    Metal206DoubleKick,
    OrchestralStringsBrass,
    AmbientPads30s,
    AcousticFingerpicked96,
    ClassicalSoloPiano96,
    RubatoPiano,
    BeatlessDrone,
    Odd3_4,
    Odd5_4,
    Odd7_8,
    Odd11_8,
    Short2_4s,
    Short4_5s,
    LongTrack5MinPlus,
    SilenceAndFadeOutTails,
    DcOffsetTrack,
    Mono1Ch,
    WideStereo2Ch,
    HotClipping0dbfs,
    QuietMinus40dbfs,
    HalfTimeTrap72,
    DoubleTimeTrap176,
    Tuning432Hz,
    Tuning445Hz,
}

#[derive(Debug)]
pub struct GeneratedFixture {
    pub wav: TempWav,
    pub channels: Vec<Vec<f32>>,
    pub meta: FixtureMetadata,
}

pub fn generate_fixture(
    spec: FixtureSpec,
    sample_rate: u32,
    encoding: WavEncoding,
    seed: u64,
) -> Result<GeneratedFixture, FixtureError> {
    if sample_rate == 0 {
        return Err(FixtureError("sample_rate must be > 0".to_string()));
    }
    let mut rng = DeterministicRng::new(seed);
    let (channels, meta) = genres::synthesize_spec(spec, sample_rate, &mut rng);
    let wav = TempWav::write_with_seed(meta.id, &channels, sample_rate, encoding, seed)?;
    Ok(GeneratedFixture {
        wav,
        channels,
        meta,
    })
}
