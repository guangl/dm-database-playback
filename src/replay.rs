use crate::{
    config::Config,
    executor::{self, Session},
    source::DuckDbRows,
};
use anyhow::{Context, Result};

/// Keep a single statement in flight so acknowledgements match DuckDB row order.
pub async fn run(config: Config) -> Result<u64> {
    let workspace = tempfile::tempdir()?;
    let command = executor::command(&config, workspace.path())?;
    log::debug!(
        "starting replay with {:?} executor",
        config.executor.interface
    );
    let mut rows = DuckDbRows::open(&config.source, config.executor.interface)?;
    let mut count = 0;
    let mut next = rows.next(count).await?;
    let mut session = Session::start(command).await?;
    while let Some(frame) = next {
        let row = count + 1;
        session
            .execute(&frame)
            .await
            .with_context(|| format!("incomplete at row {row}, {count} acknowledged"))?;
        count = row;
        next = rows.next(count).await?;
    }
    session
        .finish()
        .await
        .with_context(|| format!("executor finalization failed after {count} records"))?;
    Ok(count)
}
