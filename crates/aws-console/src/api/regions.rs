//! `GET /api/v1/regions`: the regions of AWS, and which hold something. Reads the data directory's file names; no service is called.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;

use super::json;
use crate::model::{RegionRow, RegionsView};
use crate::regions::with_data;
use crate::state::Shared;

/// `GET /api/v1/regions`.
pub async fn regions(State(s): State<Shared>) -> Response {
    let held = with_data(std::path::Path::new(&s.facts.data_dir));
    let default = s.facts.region.clone();
    // The commercial partition's: GovCloud and China are partitions of their own, with accounts of their own.
    let mut rows: Vec<RegionRow> = aws_core::regions::of_partition(aws_core::regions::AWS)
        .map(|r| RegionRow {
            code: r.code.to_owned(),
            name: r.name.to_owned(),
            has_data: held.contains(r.code) || r.code == default,
        })
        .collect();
    // The default first, then what holds something, then the rest, each by code.
    rows.sort_by(|a, b| {
        (a.code != default, !a.has_data, &a.code).cmp(&(b.code != default, !b.has_data, &b.code))
    });
    json(
        StatusCode::OK,
        &RegionsView {
            default,
            regions: rows,
        },
    )
}
