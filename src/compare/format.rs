//! Output formatting for comparison results.

use crate::cli::CompareFormat;
use super::diff::ComparisonResult;

/// Format a comparison result for output.
pub fn format_comparison(result: &ComparisonResult, format: CompareFormat) -> String {
    match format {
        CompareFormat::Table => format_as_table(result),
        CompareFormat::Json => format_as_json(result),
        CompareFormat::Markdown => format_as_markdown(result),
    }
}

fn format_as_table(result: &ComparisonResult) -> String {
    let mut output = String::new();

    // Header
    output.push_str(&format!(
        "\nComparison: {} vs {}\n",
        result.baseline_id, result.candidate_id
    ));
    output.push_str(&"=".repeat(80));
    output.push('\n');

    // Column headers
    output.push_str(&format!(
        "{:<25} {:>12} {:>12} {:>12} {:>10} {:>6}\n",
        "Metric", "Baseline", "Candidate", "Diff", "Change", ""
    ));
    output.push_str(&format!(
        "{:<25} {:>12} {:>12} {:>12} {:>10} {:>6}\n",
        "-".repeat(25),
        "-".repeat(12),
        "-".repeat(12),
        "-".repeat(12),
        "-".repeat(10),
        "-".repeat(6)
    ));

    // Rows
    for metric in &result.metrics {
        let indicator = if metric.is_improvement { "✓" } else { "✗" };
        let sign = if metric.absolute_diff >= 0.0 { "+" } else { "" };

        output.push_str(&format!(
            "{:<25} {:>12.2} {:>12.2} {:>12} {:>9.1}% {:>6}\n",
            metric.name,
            metric.baseline,
            metric.candidate,
            format!("{}{:.2}", sign, metric.absolute_diff),
            metric.percent_change,
            indicator
        ));
    }

    output.push_str(&"=".repeat(80));
    output.push('\n');

    // Summary
    let improvements = result.metrics.iter().filter(|m| m.is_improvement).count();
    let regressions = result.metrics.len() - improvements;

    output.push_str(&format!(
        "Summary: {} improvements, {} regressions\n",
        improvements, regressions
    ));

    output
}

fn format_as_json(result: &ComparisonResult) -> String {
    serde_json::to_string_pretty(result).unwrap_or_else(|_| "{}".to_string())
}

fn format_as_markdown(result: &ComparisonResult) -> String {
    let mut output = String::new();

    // Header
    output.push_str(&format!(
        "## Comparison: `{}` vs `{}`\n\n",
        result.baseline_id, result.candidate_id
    ));

    // Table header
    output.push_str("| Metric | Baseline | Candidate | Diff | Change | Status |\n");
    output.push_str("|--------|----------|-----------|------|--------|--------|\n");

    // Rows
    for metric in &result.metrics {
        let indicator = if metric.is_improvement { "✓" } else { "✗" };
        let sign = if metric.absolute_diff >= 0.0 { "+" } else { "" };

        output.push_str(&format!(
            "| {} | {:.2} | {:.2} | {}{:.2} | {:.1}% | {} |\n",
            metric.name,
            metric.baseline,
            metric.candidate,
            sign,
            metric.absolute_diff,
            metric.percent_change,
            indicator
        ));
    }

    output.push('\n');

    // Summary
    let improvements = result.metrics.iter().filter(|m| m.is_improvement).count();
    let regressions = result.metrics.len() - improvements;

    output.push_str(&format!(
        "**Summary:** {} improvements, {} regressions\n",
        improvements, regressions
    ));

    output
}
