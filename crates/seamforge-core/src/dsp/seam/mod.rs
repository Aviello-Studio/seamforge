mod analytic;
mod correlation;
mod fade_policy;
mod filters;
mod metrics;
mod preview;
mod refine;
mod render;
mod rendered_eval;
mod score;
#[cfg(test)]
mod tests;
mod wsola;

pub(crate) use analytic::SeamEvalScratch;
pub use preview::{compute_seam_preview, snap_to_zero_crossing};
pub use render::{render_loop_and_preview, render_seamless_loop};
pub(crate) use score::{EvaluatedCandidate, SeamScorer, TrackSeamStats};
