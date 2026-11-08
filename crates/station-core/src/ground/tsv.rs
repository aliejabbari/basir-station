//! BASIR's per-frame TSV files, read by their header: the first line names the columns, every
//! later line is one row. Nothing here knows a column by its position, so a build that appends a
//! column (BASIR only ever appends) or an older build without one still reads the same.
//!
//! Two faults of BASIR's own writer are recognised instead of being read as data:
//! * with more than one matcher, the per-matcher rows of a frame come out on ONE line, glued
//!   without a separator (`write_output_row` ends each matcher row without a tab or a newline):
//!   the columns before `t_frame_total_ms` of the first matcher are right, everything after is not;
//! * builds before the NO_DATA fix wrote those rows ten columns short, so every column after the
//!   match block is shifted.
//!
//! A row whose field count differs from its header's is therefore read only up to the last column
//! that is known to be in place.

use std::collections::HashMap;

/// The column names of a TSV file.
#[derive(Debug, Clone, Default)]
pub struct Header {
    names: Vec<String>,
    index: HashMap<String, usize>,
}

impl Header {
    pub fn parse(line: &str) -> Header {
        let names: Vec<String> = line.trim_end_matches(['\r', '\n']).split('\t').map(|s| s.trim().to_string()).collect();
        let mut index = HashMap::with_capacity(names.len());
        for (i, n) in names.iter().enumerate() {
            // a duplicated name keeps its first column
            index.entry(n.clone()).or_insert(i);
        }
        Header { names, index }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() || (self.names.len() == 1 && self.names[0].is_empty())
    }

    pub fn col(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }

    pub fn has(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Whether this header is the first line of a TSV of this kind: all of `required` are columns.
    pub fn is(&self, required: &[&str]) -> bool {
        required.iter().all(|c| self.has(c))
    }

    /// How many leading fields of a row with `fields` fields can be trusted.
    fn trusted(&self, fields: usize) -> usize {
        if fields == self.names.len() {
            return fields;
        }
        // glued multi-matcher line: the first matcher's columns up to (not including) its frame total
        if fields > self.names.len() {
            if let Some(i) = self.col("t_frame_total_ms") {
                return i;
            }
            return self.names.len();
        }
        // a short row: the identity, sensor and map columns come first in every BASIR build and are
        // written by the same code for every row; after the status column nothing is certain
        match self.col("matcher_name").or_else(|| self.col("basir_status")) {
            Some(i) => (i + 1).min(fields),
            None => fields,
        }
    }
}

/// One row of a TSV file, read through its header.
#[derive(Debug, Clone)]
pub struct Row<'a> {
    header: &'a Header,
    fields: Vec<&'a str>,
    trusted: usize,
}

impl<'a> Row<'a> {
    pub fn new(header: &'a Header, line: &'a str) -> Row<'a> {
        let fields: Vec<&str> = line.trim_end_matches(['\r', '\n']).split('\t').collect();
        let trusted = header.trusted(fields.len());
        Row { header, fields, trusted }
    }

    /// The file has this column (whether or not this row has a value in it).
    pub fn has_col(&self, name: &str) -> bool {
        self.header.has(name)
    }

    /// The row has exactly the header's columns.
    pub fn complete(&self) -> bool {
        self.fields.len() == self.header.len()
    }

    pub fn str(&self, name: &str) -> Option<&'a str> {
        let i = self.header.col(name)?;
        if i >= self.trusted {
            return None;
        }
        let v = self.fields.get(i)?.trim();
        if v.is_empty() { None } else { Some(v) }
    }

    /// A finite number; empty fields, `nan`, `-nan`, `inf` and text read as missing.
    pub fn f64(&self, name: &str) -> Option<f64> {
        self.str(name).and_then(num)
    }

    pub fn i64(&self, name: &str) -> Option<i64> {
        let s = self.str(name)?;
        s.parse::<i64>().ok().or_else(|| num(s).filter(|v| v.fract() == 0.0 && v.abs() < 9e15).map(|v| v as i64))
    }

    /// `1`/`0` columns (and `true`/`false`).
    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.str(name)? {
            "1" | "true" | "TRUE" | "True" => Some(true),
            "0" | "false" | "FALSE" | "False" => Some(false),
            s => num(s).map(|v| v != 0.0),
        }
    }

    /// A latitude/longitude pair from two columns, when both are a real position.
    pub fn latlon(&self, lat: &str, lon: &str) -> Option<(f64, f64)> {
        valid_ll(self.f64(lat)?, self.f64(lon)?)
    }
}

/// A number as BASIR prints it (C `%f`, ostream): `nan`, `-nan`, `inf` are not numbers here.
pub fn num(s: &str) -> Option<f64> {
    let v: f64 = s.trim().parse().ok()?;
    v.is_finite().then_some(v)
}

/// A real position: finite, within range, and not the 0/0 that an unset field holds.
pub fn valid_ll(lat: f64, lon: f64) -> Option<(f64, f64)> {
    (lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0 && !(lat.abs() < 1e-9 && lon.abs() < 1e-9)).then_some((lat, lon))
}

/// Splits a growing byte stream into complete lines; a partial last line waits for the rest.
#[derive(Debug, Default)]
pub struct LineBuffer {
    pending: Vec<u8>,
}

impl LineBuffer {
    /// Feed bytes; returns the complete lines they finish (without the newline, `\r` trimmed).
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut start = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                let mut line = std::mem::take(&mut self.pending);
                line.extend_from_slice(&bytes[start..i]);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                out.push(String::from_utf8_lossy(&line).into_owned());
                start = i + 1;
            }
        }
        self.pending.extend_from_slice(&bytes[start..]);
        // a line longer than this is not a TSV row: drop it rather than grow without bound
        if self.pending.len() > 1 << 20 {
            self.pending.clear();
        }
        out
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = "frame_index\tmohajer_frame_counter\tcamera_unix_sec\tsync_valid\tfus_lat_deg\tfus_lon_deg\tfus_alt_m\tfus_roll_deg\tfus_pitch_deg\tfus_yaw_deg\tfus_vn_mps\tfus_ve_mps\tfus_vd_mps\tfus_speed_mps\timu_acc_x_g\timu_acc_y_g\timu_acc_z_g\timu_gyr_x_dps\timu_gyr_y_dps\timu_gyr_z_dps\timu_temp_c\tgps_valid\tgps_lat_deg\tgps_lon_deg\tgps_alt_m\tgps_num_sv\tgps_hacc_m\tbaro_pressure_pa\tbaro_temp_c\tmap_zoom_raw\tmap_zoom\tmap_zoom_used_agl\tmap_dem_elevation_m\tmap_alt_msl_m\tmap_tiles_touched\tmap_tiles_cached\tmap_tiles_disk\tmap_meters_per_pixel\tmap_patch_width_px\tmap_patch_height_px\tmap_patch_width_m\tmap_patch_height_m\taltitude_agl_m\tbasir_status\tmatcher_name\tfeature_match_ok\tgeo_estimate_ok\tnum_matches\tnum_inliers\tinlier_ratio\thomography_reproj_err_px\tconfidence\thomography_filtered\thomography_filter_reason\tcenter_x_px\tcenter_y_px\tcenter_offset_px\tcenter_inside_patch\tcamera_inlier_bbox_ratio\tmap_inlier_bbox_ratio\tcenter_in_cam_bbox\tcenter_in_map_bbox\theading_used_deg\theading_estimated_deg\theading_residual_deg\theading_fullr_deg\theading_2x2_deg\traw_lat_deg\traw_lon_deg\test_lat_deg\test_lon_deg\tattitude_corrected\tattitude_corr_n_m\tattitude_corr_e_m\tattitude_corr_total_m\terr_from_fusion_m\terr_from_fusion_n_m\terr_from_fusion_e_m\tt_rotate_ms\tt_algorithm_ms\tt_homography_ms\tt_attitude_ms\tt_wrapper_ms\tt_image_load_ms\tt_map_dem_ms\tt_map_zoom_ms\tt_map_patch_ms\tt_map_total_ms\tt_matchers_total_ms\tt_callback_ms\tt_frame_total_ms\tcam_v_north\tcam_v_east\tcam_v_down\tcam_speed\tcam_course_deg\tcam_age_ms\tcam_sigma\tcam_inliers\tcam_shift_px\tcam_seq";
    // a MATCH row of the desktop Poori loop (run_20261107_073647), exactly as written
    const MATCH: &str = "20086\t428\t1466.125748\t1\t33.90162659\t51.58216476\t569.24\t7.4093\t-0.2619\t79.3084\t2.1229\t52.6331\t0.0000\t52.676\t-0.00739\t-0.02786\t-1.22749\t0.10886\t3.62403\t-0.77714\t0.00\t0\t0.00000000\t0.00000000\t0.00\t0\t0.000\t0.00\t0.00\t18\t18\t1\t1040.000000\t1612.242493\t100\t100\t0\t0.6597\t1683\t1683\t1110.23\t1110.23\t569.2\tMATCH\tsift_opencv\t1\t1\t21\t8\t0.381\t0.999\t0.3424\t0\t\t1315.95\t708.86\t492.64\t1\t0.2223\t0.0790\t1\t0\t259.31\t255.02\t-4.28\t255.02\t\t33.903069\t51.585378\t33.902420\t51.585555\t1\t-72.259\t16.290\t74.072\t325.41\t88.31\t313.20\t1.40\t129.59\t2.41\t0.00\t133.40\t11.60\t0.01\t0.00\t0.20\t0.21\t133.45\t0.00\t151.78\t\t\t\t\t\t\t\t\t\t";

    #[test]
    fn reads_the_main_tsv_by_name() {
        let h = Header::parse(MAIN);
        assert_eq!(h.len(), 101);
        let r = Row::new(&h, MATCH);
        assert!(r.complete());
        assert_eq!(r.i64("frame_index"), Some(20086));
        assert_eq!(r.str("basir_status"), Some("MATCH"));
        assert_eq!(r.latlon("est_lat_deg", "est_lon_deg"), Some((33.902420, 51.585555)));
        assert_eq!(r.f64("altitude_agl_m"), Some(569.2));
        assert_eq!(r.f64("t_frame_total_ms"), Some(151.78));
        assert_eq!(r.f64("cam_speed"), None, "empty ground-speed columns are missing, not zero");
        assert_eq!(r.str("homography_filter_reason"), None);
        assert_eq!(r.latlon("gps_lat_deg", "gps_lon_deg"), None, "0/0 is no position");
        assert_eq!(r.flag("attitude_corrected"), Some(true));
    }

    #[test]
    fn nan_and_inf_are_missing() {
        assert_eq!(num("nan"), None);
        assert_eq!(num("-nan"), None);
        assert_eq!(num("inf"), None);
        assert_eq!(num("-inf"), None);
        assert_eq!(num(" 12.5 "), Some(12.5));
        assert_eq!(num("abc"), None);
        let h = Header::parse("a\tb\tc");
        let r = Row::new(&h, "nan\t-nan\t3");
        assert_eq!((r.f64("a"), r.f64("b"), r.f64("c")), (None, None, Some(3.0)));
        assert_eq!(r.f64("missing_column"), None);
    }

    #[test]
    fn a_glued_multi_matcher_line_is_read_only_where_it_is_right() {
        let h = Header::parse(MAIN);
        // two matcher rows glued the way write_output_row writes them: the first ends with its frame
        // total and no separator, the second starts with the frame index, the ground speed comes last
        let block: Vec<&str> = MATCH.split('\t').take(91).collect();
        let first = block.join("\t");
        let second = block.join("\t").replacen("sift_opencv", "loma_trt", 1);
        let line = format!("{first}{second}\t1\t2\t3\t4\t5\t6\t7\t8\t9\t10");
        let r = Row::new(&h, &line);
        assert!(!r.complete());
        assert_eq!(r.str("matcher_name"), Some("sift_opencv"), "the first matcher's columns hold");
        assert_eq!(r.latlon("est_lat_deg", "est_lon_deg"), Some((33.902420, 51.585555)));
        assert_eq!(r.f64("t_frame_total_ms"), None, "glued with the next row's frame index");
        assert_eq!(r.f64("cam_v_north"), None, "belongs to the second row");
    }

    #[test]
    fn a_short_no_data_row_of_an_old_build_keeps_its_sensor_columns_only() {
        let h = Header::parse(MAIN);
        let full: Vec<&str> = MATCH.split('\t').collect();
        let mut short: Vec<&str> = full[..43].to_vec();
        short.extend(["NO_DATA", "", "0", "0", "0", "0", "", "", ""]);
        short.extend(std::iter::repeat_n("7", 30));
        let line = short.join("\t");
        let r = Row::new(&h, &line);
        assert_eq!(r.str("basir_status"), Some("NO_DATA"));
        assert_eq!(r.latlon("fus_lat_deg", "fus_lon_deg"), Some((33.90162659, 51.58216476)));
        assert_eq!(r.f64("t_frame_total_ms"), None);
        assert_eq!(r.f64("cam_speed"), None, "shifted columns are not read");
    }

    #[test]
    fn partial_lines_wait_for_their_end() {
        let mut b = LineBuffer::default();
        assert!(b.push(b"frame_index\tfus_lat").is_empty());
        assert_eq!(b.push(b"_deg\n1\t33."), vec!["frame_index\tfus_lat_deg".to_string()]);
        assert_eq!(b.pending(), 5);
        assert_eq!(b.push(b"9\r\n2\t34.0\n"), vec!["1\t33.9".to_string(), "2\t34.0".to_string()]);
        assert_eq!(b.pending(), 0);
        assert_eq!(b.push(b"\n"), vec![String::new()]);
    }
}
