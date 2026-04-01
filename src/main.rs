use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result};
use clap::Parser;
use copycat::{
    auth,
    backend::{SyncBackend, local::LocalBackend, ssh::SshBackend},
    cli::CliArgs,
    diff::{build_sync_plan, render_comparison_overview, render_plan},
    execute::{confirm_plan, execute_plan},
    path_spec::PathSpec,
    progress::PhaseProgress,
};

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = CliArgs::parse();
    let ignore_dirs = cli.parsed_ignore_dirs()?;
    let source: PathSpec = cli.source.parse()?;
    let destination: PathSpec = cli.destination.parse()?;

    let passwords = auth::collect_passwords(&[&source, &destination])?;
    let source_backend = build_backend(source, &passwords)?;
    let destination_backend = build_backend(destination, &passwords)?;

    let source_manifest =
        collect_manifest_with_progress(source_backend.as_ref(), false, &ignore_dirs).await?;
    let destination_manifest =
        collect_manifest_with_progress(destination_backend.as_ref(), true, &ignore_dirs).await?;
    let diff_progress = Arc::new(PhaseProgress::new(
        source_manifest
            .keys()
            .chain(destination_manifest.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
    ));
    let plan = match build_sync_plan(
        source_backend.clone(),
        destination_backend.clone(),
        &source_manifest,
        &destination_manifest,
        cli.compare_options(),
        Some(diff_progress.clone()),
    )
    .await
    {
        Ok(plan) => {
            diff_progress.finish();
            plan
        }
        Err(error) => {
            diff_progress.clear();
            return Err(error);
        }
    };

    if plan.is_empty() {
        println!("{}", render_comparison_overview(&plan));
        println!("No changes needed.");
        return Ok(());
    }

    println!("{}", render_plan(&plan));

    if !confirm_plan(cli.yes)? {
        println!("Sync cancelled.");
        return Ok(());
    }

    execute_plan(
        &plan.operations,
        source_backend.clone(),
        destination_backend.clone(),
    )
    .await?;
    println!("Sync completed successfully.");

    Ok(())
}

async fn collect_manifest_with_progress(
    backend: &dyn SyncBackend,
    allow_missing_root: bool,
    ignored_dirs: &[std::path::PathBuf],
) -> Result<copycat::backend::Manifest> {
    let progress = Arc::new(PhaseProgress::new(0));
    progress.set_current_text("scan", &backend.label());

    let result = backend
        .collect_manifest(allow_missing_root, ignored_dirs, Some(progress.clone()))
        .await;

    match result {
        Ok(manifest) => {
            progress.finish();
            Ok(manifest)
        }
        Err(error) => {
            progress.clear();
            Err(error)
        }
    }
}

fn build_backend(
    spec: PathSpec,
    passwords: &HashMap<String, String>,
) -> Result<Arc<dyn SyncBackend>> {
    match spec {
        PathSpec::Local(path) => Ok(Arc::new(LocalBackend::new(path))),
        PathSpec::Ssh(remote) => {
            let endpoint_key = remote.endpoint_key();
            let password = passwords
                .get(&endpoint_key)
                .cloned()
                .with_context(|| format!("Missing password for SSH endpoint {endpoint_key}"))?;
            Ok(Arc::new(SshBackend::new(remote, password)))
        }
    }
}
