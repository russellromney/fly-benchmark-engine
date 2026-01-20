//! Terminal UI for live benchmark progress display.
//!
//! Provides a real-time updating table showing metrics from multiple
//! concurrent benchmark cells/regions.

use crossterm::{
    cursor::{Hide, MoveTo, Show},
    execute,
    terminal::{Clear, ClearType},
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{stdout, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Metrics for a single benchmark cell/region.
#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct CellMetrics {
    pub cell_id: String,
    pub region: String,
    pub elapsed_ms: u64,
    pub total_ops: u64,
    pub throughput: f64,
    pub p50_ms: f64,
    pub p99_ms: f64,
    pub success_rate: f64,
    pub status: CellStatus,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum CellStatus {
    #[default]
    Pending,
    Running,
    Completed,
    Failed(String),
}

/// Shared state for the TUI, updated by multiple async tasks.
#[derive(Clone)]
pub struct TuiState {
    inner: Arc<Mutex<TuiStateInner>>,
}

struct TuiStateInner {
    cells: HashMap<String, CellMetrics>,
    cell_order: Vec<String>,
    total_cells: usize,
    completed_cells: usize,
    failed_cells: usize,
    start_time: Instant,
    total_duration_secs: u64,
}

impl TuiState {
    pub fn new(cell_ids: Vec<String>, total_duration_secs: u64) -> Self {
        let mut cells = HashMap::new();
        for id in &cell_ids {
            cells.insert(
                id.clone(),
                CellMetrics {
                    cell_id: id.clone(),
                    ..Default::default()
                },
            );
        }
        Self {
            inner: Arc::new(Mutex::new(TuiStateInner {
                cells,
                cell_order: cell_ids,
                total_cells: 0,
                completed_cells: 0,
                failed_cells: 0,
                start_time: Instant::now(),
                total_duration_secs,
            })),
        }
    }

    pub fn set_total_cells(&self, total: usize) {
        self.inner.lock().total_cells = total;
    }

    /// Update metrics for a cell from a streaming update.
    pub fn update_cell(&self, cell_id: &str, update: CellMetrics) {
        let mut inner = self.inner.lock();
        if let Some(cell) = inner.cells.get_mut(cell_id) {
            *cell = update;
        } else {
            // New cell we haven't seen
            inner.cell_order.push(cell_id.to_string());
            inner.cells.insert(cell_id.to_string(), update);
        }
    }

    /// Mark a cell as completed.
    pub fn complete_cell(&self, cell_id: &str, metrics: CellMetrics) {
        let mut inner = self.inner.lock();
        inner.completed_cells += 1;
        if let Some(cell) = inner.cells.get_mut(cell_id) {
            *cell = CellMetrics {
                status: CellStatus::Completed,
                ..metrics
            };
        }
    }

    /// Mark a cell as failed.
    pub fn fail_cell(&self, cell_id: &str, error: &str) {
        let mut inner = self.inner.lock();
        inner.failed_cells += 1;
        if let Some(cell) = inner.cells.get_mut(cell_id) {
            cell.status = CellStatus::Failed(error.to_string());
        }
    }

    /// Get a snapshot of current state for rendering.
    fn snapshot(&self) -> (Vec<CellMetrics>, usize, usize, usize, Duration, u64) {
        let inner = self.inner.lock();
        let cells: Vec<CellMetrics> = inner
            .cell_order
            .iter()
            .filter_map(|id| inner.cells.get(id).cloned())
            .collect();
        (
            cells,
            inner.total_cells,
            inner.completed_cells,
            inner.failed_cells,
            inner.start_time.elapsed(),
            inner.total_duration_secs,
        )
    }

    /// Check if all cells are done.
    pub fn is_complete(&self) -> bool {
        let inner = self.inner.lock();
        inner.completed_cells + inner.failed_cells >= inner.total_cells && inner.total_cells > 0
    }
}

/// Live TUI renderer using crossterm.
pub struct LiveTui {
    state: TuiState,
    last_render_lines: usize,
}

impl LiveTui {
    pub fn new(state: TuiState) -> Self {
        Self {
            state,
            last_render_lines: 0,
        }
    }

    /// Initialize the TUI (hide cursor, etc).
    pub fn init(&self) -> std::io::Result<()> {
        execute!(stdout(), Hide)?;
        Ok(())
    }

    /// Cleanup the TUI (show cursor, etc).
    pub fn cleanup(&self) -> std::io::Result<()> {
        execute!(stdout(), Show)?;
        println!(); // Final newline
        Ok(())
    }

    /// Render the current state to the terminal.
    pub fn render(&mut self) -> std::io::Result<()> {
        let (cells, total, completed, failed, elapsed, total_duration) = self.state.snapshot();

        // Clear previous output
        if self.last_render_lines > 0 {
            execute!(
                stdout(),
                MoveTo(0, 0),
                Clear(ClearType::FromCursorDown)
            )?;
        }

        let mut out = stdout();

        // Header
        writeln!(out, "\x1b[1;36m{:─^76}\x1b[0m", " Live Benchmark Progress ")?;
        writeln!(out)?;

        // Progress bar (manual rendering since ProgressBar doesn't impl Display)
        let pct = if total_duration > 0 {
            ((elapsed.as_secs() as f64 / total_duration as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        let bar_width = 40;
        let filled = ((pct / 100.0) * bar_width as f64) as usize;
        let empty = bar_width - filled;
        writeln!(
            out,
            "\x1b[32m●\x1b[0m [{:02}:{:02}] [\x1b[36m{}\x1b[34m{}\x1b[0m] {:.0}% {}/{} cells ({} failed)",
            elapsed.as_secs() / 60,
            elapsed.as_secs() % 60,
            "=".repeat(filled),
            "-".repeat(empty),
            pct,
            completed,
            total,
            failed
        )?;
        writeln!(out)?;

        // Table header
        writeln!(
            out,
            "\x1b[1m{:<12} {:>10} {:>10} {:>10} {:>10} {:>10} {:>8}\x1b[0m",
            "Cell", "Region", "Ops", "Throughput", "p50", "p99", "Status"
        )?;
        writeln!(out, "{}", "─".repeat(76))?;

        // Table rows
        let mut lines = 6; // Header + progress + table header
        for cell in &cells {
            let status_str = match &cell.status {
                CellStatus::Pending => "\x1b[90m○ pending\x1b[0m".to_string(),
                CellStatus::Running => "\x1b[33m● running\x1b[0m".to_string(),
                CellStatus::Completed => "\x1b[32m✓ done\x1b[0m".to_string(),
                CellStatus::Failed(e) => format!("\x1b[31m✗ {}\x1b[0m", truncate(e, 10)),
            };

            let throughput_str = if cell.throughput > 0.0 {
                format!("{:.0}/s", cell.throughput)
            } else {
                "-".to_string()
            };

            let p50_str = if cell.p50_ms > 0.0 {
                format!("{:.1}ms", cell.p50_ms)
            } else {
                "-".to_string()
            };

            let p99_str = if cell.p99_ms > 0.0 {
                format!("{:.1}ms", cell.p99_ms)
            } else {
                "-".to_string()
            };

            writeln!(
                out,
                "{:<12} {:>10} {:>10} {:>10} {:>10} {:>10} {:>8}",
                truncate(&cell.cell_id, 12),
                truncate(&cell.region, 10),
                cell.total_ops,
                throughput_str,
                p50_str,
                p99_str,
                status_str
            )?;
            lines += 1;
        }

        writeln!(out, "{}", "─".repeat(76))?;
        lines += 1;

        // Summary
        writeln!(
            out,
            "Elapsed: {:.1}s | Completed: {}/{} | Failed: {}",
            elapsed.as_secs_f64(),
            completed,
            total,
            failed
        )?;
        lines += 1;

        out.flush()?;
        self.last_render_lines = lines;

        Ok(())
    }

    /// Run the TUI render loop until all cells complete.
    pub async fn run_until_complete(&mut self) -> std::io::Result<()> {
        self.init()?;

        loop {
            self.render()?;

            if self.state.is_complete() {
                break;
            }

            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        // Final render
        self.render()?;
        self.cleanup()?;

        Ok(())
    }
}

impl Drop for LiveTui {
    fn drop(&mut self) {
        let _ = execute!(stdout(), Show);
    }
}

fn truncate(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        format!("{}…", &s[..max_len - 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tui_state_update() {
        let state = TuiState::new(vec!["cell1".to_string(), "cell2".to_string()], 60);
        state.set_total_cells(2);

        state.update_cell(
            "cell1",
            CellMetrics {
                cell_id: "cell1".to_string(),
                region: "iad".to_string(),
                throughput: 100.0,
                status: CellStatus::Running,
                ..Default::default()
            },
        );

        let (cells, total, completed, _, _, _) = state.snapshot();
        assert_eq!(total, 2);
        assert_eq!(completed, 0);
        assert_eq!(cells[0].throughput, 100.0);
    }

    #[test]
    fn test_tui_state_complete() {
        let state = TuiState::new(vec!["cell1".to_string()], 60);
        state.set_total_cells(1);

        state.complete_cell(
            "cell1",
            CellMetrics {
                cell_id: "cell1".to_string(),
                throughput: 150.0,
                ..Default::default()
            },
        );

        assert!(state.is_complete());
    }
}
