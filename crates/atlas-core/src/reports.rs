use crate::{
    index::Index,
    models::{EntryKind, ScanStatus, SearchQuery},
    AtlasError, Result,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportFormat {
    Json,
    Csv,
}
/// JSON exports the summary and truthful limitations. CSV streams paginated indexed entries.
pub fn export(index: &Index, scan_id: &str, format: ReportFormat) -> Result<String> {
    let summary = index
        .summary(scan_id)?
        .ok_or_else(|| AtlasError::Invalid("Analyse introuvable".into()))?;
    match format {
        ReportFormat::Json => Ok(serde_json::to_string_pretty(&serde_json::json!({
            "schema_version":1,"summary":summary,
            "measurement":"logical_bytes counts distinct accessible physical files once; allocated_bytes excludes directory metadata and unavailable areas",
            "snapshot_is_atomic":false,"units":"bytes"
        }))?),
        ReportFormat::Csv => {
            let count = index
                .query(
                    scan_id,
                    &SearchQuery {
                        limit: 1,
                        ..SearchQuery::default()
                    },
                )?
                .total;
            if count > 100_000 {
                return Err(AtlasError::Invalid("Le rapport CSV est limité à 100 000 éléments pour préserver la mémoire. Le rapport JSON de synthèse reste disponible.".into()));
            }
            let mut output = "path,kind,logical_bytes,allocated_bytes,category,file_count,accounted,scan_status,scan_finished_unix\r\n".to_owned();
            let status = match summary.status {
                ScanStatus::Running => "running",
                ScanStatus::Complete => "complete",
                ScanStatus::Cancelled => "cancelled",
                ScanStatus::Failed => "failed",
            };
            let finished = summary
                .finished_unix
                .map(|n| n.to_string())
                .unwrap_or_default();
            let mut query = SearchQuery {
                limit: 500,
                ..SearchQuery::default()
            };
            loop {
                let page = index.query(scan_id, &query)?;
                if page.entries.is_empty() {
                    break;
                }
                for entry in page.entries {
                    // Prefix spreadsheet formulas so a path cannot execute as a formula on export.
                    let risky = entry
                        .path
                        .trim_start_matches(|c: char| c.is_whitespace() || c.is_control())
                        .starts_with(['=', '+', '-', '@']);
                    let safe_path = if risky {
                        format!("'{}", entry.path)
                    } else {
                        entry.path
                    };
                    let quoted = format!("\"{}\"", safe_path.replace('"', "\"\""));
                    output.push_str(&format!(
                        "{},{},{},{},{},{},{},{},{}\r\n",
                        quoted,
                        if entry.kind == EntryKind::File {
                            "file"
                        } else {
                            "directory"
                        },
                        entry.logical_bytes,
                        entry
                            .allocated_bytes
                            .map(|n| n.to_string())
                            .unwrap_or_default(),
                        entry.category.as_str(),
                        entry.file_count,
                        entry.accounted,
                        status,
                        finished
                    ));
                }
                query.offset += query.limit;
                if query.offset as u64 >= page.total {
                    break;
                }
            }
            Ok(output)
        }
    }
}
