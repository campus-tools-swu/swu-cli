# swu-cli Codex Agent Guardrails

## Hard Rules (Never Violate)
1. **Strict Path Ownership**: ONLY create/edit files inside your task's `Owned Paths`. NEVER modify root `Cargo.toml`, `Cargo.lock`, `crates/swu-core/**`, or any sibling crate during Wave 1/2.
2. **No New Dependencies**: All workspace dependencies are pre-declared and locked in Wave 0. If a required dependency is genuinely missing, STOP and report to the coordinator instead of editing `Cargo.toml` / `Cargo.lock`.
3. **100% Offline Tests**: Unit and integration tests MUST NEVER make live network calls (`*.swu.edu.cn`, `211.83.23.198`, `restapi.amap.com`, `nominatim.openstreetmap.org`). Always use `wiremock` and local fixtures.
4. **Security & Redaction Invariants**:
   - No `unwrap()`, `expect()`, or `panic!()` in non-test library code.
   - All `reqwest::Client` instances MUST configure `redirect::Policy::none()`.
   - Business APIs MUST reject all 3xx responses (never forward tokens, cookies, or forms).
   - NEVER log, print, return in error messages, or write to status files any password, token, ticket, cookie, captcha text, or raw server response body. Use `SecretString` and reviewed static Chinese messages in `SwuError`.
   - NEVER write plaintext passwords into cache/vault files. Refuse symlinks on cache and lock files; enforce POSIX `0600` on private files.
   - Check-in submission: at most ONE submit POST per run, pre-checked by single read-only `cqlc/verify` (`isArea == true`), followed by at most 4 read-only read-back confirmations. Never guess incomplete leave pages or invalid coordinates.
5. **License Hygiene**: Project license is `AGPL-3.0-only`. Retain `GPL-3.0-only` attribution headers on files derived from `yoouzic/youziauth` (`swu-ocr` CNN module).
6. **Mandatory Exit Gate**: Before finishing, your owned crate MUST pass:
   - `cargo fmt --check`
   - `cargo clippy -p <your-crate> --all-targets -- -D warnings`
   - `cargo test -p <your-crate>`
