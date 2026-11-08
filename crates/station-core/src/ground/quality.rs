//! The expected error of a Poori fix and its Quality byte, as BASIR computes them
//! (src/poori_quality.cpp and src/poori_quality_tables.inc of feature/poori 7948b22, ported):
//! sigma_m is the 68th percentile of the ground error of fixes like this one, per source and per band
//! of height above ground and of the quantity that predicts it; Quality = round(100 - sigma).
//!
//! Only for runs whose build did not log what it sent: a build with `basir_poori_tx.tsv` writes its
//! own sigma and Quality, and those are what the ground station shows.

use super::records::FixSource;

const AGL_EDGES: [f64; 3] = [200.0, 400.0, 700.0];
const MATCHER_EDGES: [f64; 5] = [15.0, 30.0, 60.0, 120.0, 250.0];
const MATCHER_SIGMA: [[f64; 6]; 4] = [
    [12.0, 5.5, 4.4, 4.4, 4.4, 4.4],
    [16.4, 16.4, 13.2, 9.6, 9.6, 9.6],
    [13.6, 13.6, 13.6, 12.2, 9.5, 9.5],
    [77.2, 36.3, 22.3, 19.5, 19.5, 19.5],
];
const SINGLE_EDGES: [f64; 4] = [1.1, 1.25, 1.5, 2.0];
const SINGLE_SIGMA: [[f64; 5]; 4] = [
    [16.6, 16.6, 16.6, 16.6, 16.6],
    [16.6, 16.6, 16.6, 16.6, 16.6],
    [14.2, 14.2, 14.2, 12.0, 11.0],
    [23.0, 23.0, 23.0, 23.0, 20.9],
];
const FILTER_EDGES: [f64; 4] = [0.98, 0.99, 0.997, 0.999];
const FILTER_SIGMA: [[f64; 5]; 4] = [
    [5.2, 5.2, 5.2, 5.2, 5.2],
    [19.5, 19.5, 11.6, 11.0, 11.0],
    [24.4, 16.2, 12.4, 11.3, 10.4],
    [36.7, 33.9, 20.2, 18.8, 17.9],
];

fn band(edges: &[f64], v: f64) -> usize {
    let mut i = 0;
    while i < edges.len() && v >= edges[i] {
        i += 1;
    }
    i
}

/// Whether BASIR has a Quality calibration for fixes of this matcher type (only LoMa 416 on TensorRT).
pub fn matcher_calibrated(kind: &str) -> bool {
    kind == "loma_trt"
}

/// `predicted_sigma_m`: the fix's expected (68 %) horizontal error, metres.
pub fn predicted_sigma_m(source: FixSource, agl_m: Option<f64>, matcher_kind: Option<&str>, inliers: Option<i64>, margin_over_gate: Option<f64>, filter_mass: Option<f64>) -> f64 {
    let a = band(&AGL_EDGES, agl_m.filter(|x| x.is_finite()).unwrap_or(1e9));
    match source {
        FixSource::Matcher => {
            if !matcher_kind.map(matcher_calibrated).unwrap_or(false) {
                return 100.0;
            }
            MATCHER_SIGMA[a][band(&MATCHER_EDGES, inliers.unwrap_or(0) as f64)]
        }
        FixSource::ClassicalSingle => SINGLE_SIGMA[a][band(&SINGLE_EDGES, margin_over_gate.unwrap_or(0.0))],
        FixSource::ClassicalFilter => FILTER_SIGMA[a][band(&FILTER_EDGES, filter_mass.unwrap_or(0.0))],
        FixSource::Unknown => 100.0,
    }
}

/// `quality_from_sigma`: round(100 - sigma), clamped to 0..100.
pub fn quality_from_sigma(sigma_m: f64) -> i64 {
    if !sigma_m.is_finite() {
        return 0;
    }
    (100.0 - sigma_m).clamp(0.0, 100.0).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_like_basir() {
        assert_eq!(band(&AGL_EDGES, 199.9), 0);
        assert_eq!(band(&AGL_EDGES, 200.0), 1, "an edge belongs to the band above");
        assert_eq!(band(&AGL_EDGES, 1e9), 3);
        assert_eq!(predicted_sigma_m(FixSource::Matcher, Some(605.0), Some("loma_trt"), Some(128), None, None), 9.5);
        assert_eq!(predicted_sigma_m(FixSource::Matcher, Some(605.0), Some("loma_trt"), Some(119), None, None), 12.2);
        assert_eq!(predicted_sigma_m(FixSource::Matcher, Some(605.0), Some("lightglue_onnx"), Some(500), None, None), 100.0, "uncalibrated: Quality 0");
        assert_eq!(quality_from_sigma(100.0), 0);
        assert_eq!(quality_from_sigma(9.5), 91, "C lround: half away from zero");
        assert_eq!(quality_from_sigma(12.2), 88);
        assert_eq!(predicted_sigma_m(FixSource::ClassicalFilter, Some(550.0), None, None, None, Some(0.9995)), 10.4);
        assert_eq!(predicted_sigma_m(FixSource::ClassicalSingle, Some(150.0), None, None, Some(1.3), None), 16.6);
    }
}
