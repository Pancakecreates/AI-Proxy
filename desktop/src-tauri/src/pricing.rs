use crate::types::{AppSettings, BackendKind, ModelPricing};

pub fn default_api_pricing(model_id: &str) -> ModelPricing {
    let lower = model_id.to_lowercase();
    if lower.contains("opus") {
        ModelPricing { input_per_1m_usd: 15.0, output_per_1m_usd: 75.0, billable: false }
    } else if lower.contains("sonnet") || lower.contains("fable") || lower.contains("mythos") {
        ModelPricing { input_per_1m_usd: 3.0, output_per_1m_usd: 15.0, billable: false }
    } else if lower.contains("haiku") {
        ModelPricing { input_per_1m_usd: 0.8, output_per_1m_usd: 4.0, billable: false }
    } else if lower.contains("gemini-4-neon") || lower.contains("gemini-4-carbon") || lower.contains("pro") {
        ModelPricing { input_per_1m_usd: 1.25, output_per_1m_usd: 10.0, billable: false }
    } else if lower.contains("gemini") || lower.contains("flash") {
        ModelPricing { input_per_1m_usd: 0.15, output_per_1m_usd: 0.60, billable: false }
    } else if lower.contains("gpt-5") || lower.contains("gpt-6") || lower.contains("codex") {
        ModelPricing { input_per_1m_usd: 2.0, output_per_1m_usd: 8.0, billable: false }
    } else if lower.contains("grok") {
        ModelPricing { input_per_1m_usd: 3.0, output_per_1m_usd: 15.0, billable: false }
    } else if lower.contains("deepseek") {
        ModelPricing { input_per_1m_usd: 0.55, output_per_1m_usd: 2.19, billable: false }
    } else if lower.contains("kimi") || lower.contains("glm") || lower.contains("qwen") || lower.contains("minimax") {
        ModelPricing { input_per_1m_usd: 0.50, output_per_1m_usd: 2.0, billable: false }
    } else {
        ModelPricing { input_per_1m_usd: 1.50, output_per_1m_usd: 6.0, billable: false }
    }
}

/// Fraction of the input price for cached tokens. Exact for Anthropic
/// (cache read = 0.1x input); for OpenAI cache hits the actual discount is smaller
/// (~0.25-0.5x depending on the model) — this is a deliberate approximation
/// on the understating side, still more accurate than counting the cache at full price.
const CACHE_READ_PRICE_RATIO: f64 = 0.1;

pub fn calculate_costs(
    settings: &AppSettings,
    backend_kind: BackendKind,
    native_model_id: &str,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
) -> (f64, f64) {
    let pricing = settings
        .custom_pricing
        .get(native_model_id)
        .cloned()
        .unwrap_or_else(|| default_api_pricing(native_model_id));

    // input_tokens already excludes the cached part: both parsers normalize usage
    // normalize it to «uncached input» (Anthropic does this by default,
    // for OpenAI cached_tokens is subtracted during parsing).
    let eq_usd = (input_tokens as f64 / 1_000_000.0) * pricing.input_per_1m_usd
        + (cache_read_tokens as f64 / 1_000_000.0) * pricing.input_per_1m_usd * CACHE_READ_PRICE_RATIO
        + (output_tokens as f64 / 1_000_000.0) * pricing.output_per_1m_usd;

    let cost_usd = if uses_per_token_billing(settings, backend_kind, &pricing) { eq_usd } else { 0.0 };
    (round_usd(cost_usd), round_usd(eq_usd))
}

fn round_usd(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

pub fn uses_per_token_billing(
    settings: &AppSettings,
    backend_kind: BackendKind,
    pricing: &ModelPricing,
) -> bool {
    pricing.billable
        || backend_kind == BackendKind::External
        || (backend_kind == BackendKind::Grok
            && settings.xai_api_key.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false))
}

pub fn estimate_tokens_from_chars(chars: usize) -> u64 {
    if chars == 0 {
        return 0;
    }
    ((chars as f64) / 3.5).ceil().max(1.0) as u64
}

pub fn error_turn_counters(
    backend_started: bool,
    cancelled: bool,
    partial: &crate::types::PartialUsage,
    est_in_chars: usize,
) -> (u64, u64, u64, f64, &'static str) {
    let input_tokens = if partial.usage_seen {
        partial.measured_input
    } else if backend_started && (cancelled || partial.stream_activity) {
        estimate_tokens_from_chars(est_in_chars)
    } else {
        0
    };
    let output_tokens = if partial.usage_seen {
        partial.measured_output
    } else {
        estimate_tokens_from_chars(partial.streamed_out_chars)
    };
    let cache_read_tokens = partial.measured_cache;
    let acu = partial.acu;
    let usage_source = if partial.has_measured() { "measured" } else { "estimated" };
    (input_tokens, output_tokens, cache_read_tokens, acu, usage_source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PartialUsage;

    #[test]
    fn cancelled_in_flight_counts_estimated_input() {
        let partial = PartialUsage::default();
        let (inp, out, _, _, src) = error_turn_counters(true, true, &partial, 3500);
        assert_eq!(inp, 1000);
        assert_eq!(out, 0);
        assert_eq!(src, "estimated");
    }

    #[test]
    fn measured_usage_always_wins_even_on_error() {
        let mut partial = PartialUsage::default();
        partial.note_usage(120_000, 3400, 80_000, 1.75);
        let (inp, out, cache, acu, src) = error_turn_counters(true, false, &partial, 100);
        assert_eq!(inp, 120_000);
        assert_eq!(out, 3400);
        assert_eq!(cache, 80_000);
        assert!((acu - 1.75).abs() < f64::EPSILON);
        assert_eq!(src, "measured");
    }

    #[test]
    fn full_cache_hit_measured_zero_is_not_estimated() {
        let mut partial = PartialUsage::default();
        partial.note_usage(0, 500, 120_000, 0.0);
        partial.note_streamed_text(1750);
        let (inp, out, cache, _, src) = error_turn_counters(true, false, &partial, 420_000);
        assert_eq!(inp, 0);
        assert_eq!(out, 500);
        assert_eq!(cache, 120_000);
        assert_eq!(src, "measured");
    }

    #[test]
    fn error_before_backend_start_consumes_nothing() {
        let mut partial = PartialUsage::default();
        partial.note_streamed_text(0);
        let (inp, out, _, acu, _) = error_turn_counters(false, false, &partial, 5000);
        assert_eq!(inp, 0);
        assert_eq!(out, 0);
        assert_eq!(acu, 0.0);
    }

    #[test]
    fn error_before_backend_start_even_if_cancelled_consumes_nothing() {
        let partial = PartialUsage::default();
        let (inp, out, _, _, _) = error_turn_counters(false, true, &partial, 5000);
        assert_eq!(inp, 0);
        assert_eq!(out, 0);
    }

    #[test]
    fn streamed_partial_output_is_estimated_on_cancel() {
        let mut partial = PartialUsage::default();
        partial.note_streamed_text(700);
        let (inp, out, _, _, _) = error_turn_counters(true, true, &partial, 3500);
        assert_eq!(inp, 1000);
        assert_eq!(out, 200);
    }

    #[test]
    fn mid_stream_error_with_activity_counts_input_but_not_before_start() {
        let mut partial = PartialUsage::default();
        partial.note_streamed_text(70);
        let (inp, _, _, _, _) = error_turn_counters(true, false, &partial, 3500);
        assert_eq!(inp, 1000);
        let (inp_none, _, _, _, _) = error_turn_counters(true, false, &PartialUsage::default(), 3500);
        assert_eq!(inp_none, 0);
    }
}
