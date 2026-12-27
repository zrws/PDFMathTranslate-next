//! Limit the desktop bridge to the settings edited in the advanced dialog.
//! In particular credentials only travel in the write direction. The main
//! settings screen can keep its own unsaved changes while this dialog is open.
use super::*;
use reqwest::Method;

const OPTIONS: &[&str] = &[
    "provider_options",
    "rpc_doclayout",
    "term_service",
    "term_base_url",
    "term_model",
    "term_provider_options",
    "term_qps",
    "term_pool_max_workers",
    "min_text_length",
    "max_pages_per_part",
    "short_line_split_factor",
    "non_formula_line_iou_threshold",
    "figure_table_protection_threshold",
    "formular_font_pattern",
    "formular_char_pattern",
    "skip_clean",
    "enhance_compatibility",
    "skip_scanned_detection",
    "ocr_workaround",
    "no_merge_alternating_line_numbers",
    "no_remove_non_formula_lines",
    "skip_formula_offset_calculation",
];
const READ_ONLY: &[&str] = &[
    "active_channel_id",
    "active_channel_name",
    "active_channel_revision",
    "service",
    "term_services",
    "term_api_key_set",
    "rpc_doclayout_invalid",
];

impl App {
    pub(super) async fn advanced_settings(&self) -> Result<Value> {
        let mut info = self.api()?.get("api/settings").await?;
        info.as_object_mut()
            .context("读取高级设置失败。")?
            .retain(|k, _| OPTIONS.contains(&k.as_str()) || READ_ONLY.contains(&k.as_str()));
        Ok(info)
    }

    pub(super) async fn save_advanced(&mut self, mut data: Value) -> Result<()> {
        ensure!(
            data["channel"] == self.state["activeChannelId"]
                && data["revision"].as_u64() == Some(self.revision),
            "启用的渠道已变更，请重新打开高级设置。"
        );
        let mut body = data["settings"].take();
        let mut keys = body.as_object().context("高级设置格式不正确。")?.keys();
        ensure!(
            keys.all(|k| k == "term_api_key" || OPTIONS.contains(&k.as_str())),
            "含未授权的高级选项。"
        );
        body["expected_channel_id"] = data["channel"].take();
        body["expected_channel_revision"] = data["revision"].take();
        let saved = self
            .api()?
            .send(Method::PUT, "api/settings", &body, None)
            .await?;
        state::advanced_effects(&mut self.state, &saved);
        self.state["notice"] = json!("高级设置已保存，将用于新任务。");
        Ok(())
    }
}
