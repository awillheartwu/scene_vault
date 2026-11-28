use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionSettings {
    pub python_executable_path: Option<String>,
    pub python_module_root: Option<String>,
    pub yunet_model_path: Option<String>,
    pub sface_model_path: Option<String>,
    /// Recognition embedding provider: `sface` (default) or `arcface`.
    /// ArcFace is optional and never bundled with the app (non-commercial
    /// model license); the user points at their own ONNX file.
    pub recognizer: Option<String>,
    pub arcface_model_path: Option<String>,
    pub font_path: Option<String>,
}

/// One font file available for annotation, either bundled with the app or
/// dropped into the local fonts directory by the setup script.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundledFont {
    pub name: String,
    pub path: String,
}

/// Per-request output options, derived from the effective archive policy.
#[derive(Debug, Clone, Copy, Default)]
pub struct VisionOutputOptions {
    /// None preserves Pillow's level 6; explicit levels must be in 0..=9.
    pub png_compress_level: Option<u8>,
}

/// Tunable Python vision parameters, stored under `capture.processing`.
/// Every field is optional: unset fields keep the Python-side defaults.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ProcessingSettings {
    pub detection: Option<DetectionSettings>,
    pub annotation: Option<AnnotationSettings>,
    pub crop: Option<CropSettings>,
    /// Manual primary-face framing: how far to search around the frame when it
    /// holds no face, and what to do when it holds several.
    pub roi: Option<RoiSettings>,
    /// Close-up detection: run an extra downscaled pass on large images and
    /// adopt it only when it clearly holds the more complete face.
    pub big_face: Option<BigFaceSettings>,
    /// When false, the Python worker skips drawing the character name onto a
    /// labeled copy; recognition, face features and Face Bank suggestions are
    /// unaffected. `None` keeps the historical default (annotate on).
    pub annotate_person: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct BigFaceSettings {
    /// When false the automatic downscaled pass is disabled; an explicit
    /// per-capture `normalized` override still applies.
    pub enabled: Option<bool>,
    /// Images whose long side is below this never run the extra pass.
    pub min_image_side: Option<i64>,
    /// The downscaled pass only wins for faces at least this large (pixels,
    /// measured after mapping back to the original image).
    pub min_face_size: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RoiSettings {
    /// Extra margin (fraction of the frame) used by the retry detection pass.
    pub expand_ratio: Option<f64>,
    /// "error" keeps the manual selection strict; "largest" and "sharpest" pick
    /// one face automatically when the frame covers several.
    pub multiple_faces: Option<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct DetectionSettings {
    pub score_threshold: Option<f64>,
    pub nms_threshold: Option<f64>,
    pub top_k: Option<i64>,
    pub area_weight: Option<f64>,
    pub confidence_weight: Option<f64>,
    pub center_weight: Option<f64>,
    pub sharpness_weight: Option<f64>,
    pub edge_penalty_weight: Option<f64>,
    pub edge_margin_ratio: Option<f64>,
    pub min_sharpness: Option<f64>,
    pub blur_penalty_weight: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnotationSettings {
    pub text_color: Option<[u8; 3]>,
    pub stroke_color: Option<[u8; 3]>,
    pub stroke_width: Option<i64>,
    pub padding: Option<i64>,
    /// Symmetric pixel expansion of the detected face reference box used for
    /// text placement. `padding` remains the canvas safety/text gap.
    pub face_box_expansion: Option<i64>,
    /// Preferred text position relative to the detected face:
    /// `above`, `right`, `below` or `left`.
    pub face_text_position: Option<String>,
    pub fallback_position: Option<String>,
    /// Custom text placement relative to the face box when
    /// `face_text_position` is `custom`; multiples of box width/height.
    pub text_offset_x: Option<f64>,
    pub text_offset_y: Option<f64>,
    pub font_size: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CropSettings {
    pub aspect_ratio: Option<String>,
    pub scale_x: Option<f64>,
    pub scale_top: Option<f64>,
    pub scale_bottom: Option<f64>,
    pub min_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateVisionSettingsInput {
    pub settings: VisionSettings,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionHealth {
    pub status: String,
    pub engine_version: Option<String>,
    pub python_version: Option<String>,
    pub process_screenshot_available: bool,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRuntimeStatus {
    pub engine_status: String,
    pub worker_status: String,
    pub active_capture_item_id: Option<String>,
    pub active_capture_source_path: Option<String>,
    pub queued_count: i64,
    pub archive_pending_count: i64,
    /// Awaiting-label captures whose face feature has not been extracted yet
    /// (the serial pre-label batch). Drives the "remaining in batch" hint.
    pub prelabel_pending_count: i64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionProcessData {
    // Feature-only extraction requests (annotate=false) return a null
    // annotatedPath, so this must stay optional.
    pub annotated_path: Option<String>,
    pub avatar_path: Option<String>,
    pub face_box: Option<serde_json::Value>,
    #[serde(default)]
    pub face_feature: Option<Vec<f64>>,
    /// Recognition model identity that produced `face_feature`, reported by
    /// Python. Absent when no feature was produced (old engines also omit it).
    #[serde(default)]
    pub face_feature_model_id: Option<String>,
    #[serde(default)]
    pub face_feature_model_version: Option<String>,
    /// Number of faces YuNet detected on the screenshot; absent when
    /// detection was skipped or the engine predates the field.
    #[serde(default)]
    pub face_count: Option<i64>,
    /// Laplacian-variance sharpness of the primary face; used by the
    /// sample-enrollment quality gate.
    #[serde(default)]
    pub face_sharpness: Option<f64>,
    /// Share of the image occupied by the primary face (0.0..=1.0); used by
    /// the sample-enrollment quality gate to reject background/tiny faces.
    #[serde(default)]
    pub face_area_ratio: Option<f64>,
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Python-side phase timings used to compare one-shot and persistent
    /// worker execution. Older engines omit the object entirely.
    #[serde(default)]
    pub timings: Option<VisionTimings>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VisionTimings {
    pub processor_init_ms: Option<f64>,
    pub read_ms: Option<f64>,
    pub detect_ms: Option<f64>,
    pub feature_ms: Option<f64>,
    pub annotate_ms: Option<f64>,
    pub crop_ms: Option<f64>,
    pub write_ms: Option<f64>,
    pub encode_write_ms: Option<f64>,
    pub fsync_ms: Option<f64>,
    pub rename_ms: Option<f64>,
    pub process_total_ms: Option<f64>,
    pub service_total_ms: Option<f64>,
}
