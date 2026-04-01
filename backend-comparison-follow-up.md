# Backend Comparison Follow-Up

This project now supports hybrid comparison, but remote large-file diffs still pay the cost of full-file reads because `SyncBackend` only exposes `read_file()`.

## Goals

- Avoid downloading entire large files just to compare them.
- Reuse SSH sessions during diff and execution phases.
- Keep local and SSH backends behind the same comparison-oriented API.

## Proposed Refactor

1. Extend `SyncBackend` with range-oriented reads for comparison:
   - `read_range(&self, relative_path: &Path, offset: u64, length: usize) -> Result<Vec<u8>>`
   - Optionally add `open_reader()` later if a streaming exact mode becomes necessary.
2. Move sampled comparison to operate on sampled ranges instead of full buffers:
   - Read the first, middle, and last windows only.
   - Keep exact mode on `read_file()` at first, then migrate exact mode to streaming.
3. Add SSH session reuse:
   - Maintain one authenticated SSH/SFTP session per backend instance.
   - Serialize session setup once and reuse it across reads, writes, and deletes.
   - Revisit diff parallelism after session reuse so the worker count does not create avoidable connection churn.
4. Add backend-focused tests:
   - Local `read_range()` correctness at boundaries and EOF.
   - SSH sampled comparison parity with local behavior.
   - Regression coverage for large files that differ outside sampled regions.

## Expected Impact

- Hybrid comparison becomes meaningfully cheaper over Wi-Fi and SSH, not just on CPU.
- Peak memory usage drops because comparison no longer requires loading two whole large files at once.
- The exact mode remains available for users who want full-content comparison.
