default: build test 

build:
  cargo build --all-features --workspace

lint:
  typos
  cargo clippy --all-targets --all-features --workspace -- -D warnings

test:
  cargo test --all-features --workspace

# Rewrites .config/config.schema.json from the types that read a configuration
schema:
  NOSTUI_UPDATE_SCHEMA=1 cargo test --lib config::schema

test-cov:
  cargo llvm-cov --all-features --workspace

# The binary first: both are written to target/doc/nostui, and the library's is the one to read
doc:
  cargo rustdoc --bin nostui --all-features -- --document-private-items
  cargo doc --no-deps --document-private-items --all-features --workspace

fmt:
  cargo fmt --all

run:
  cargo run

bench:
  cargo bench

[macos]
log-tailf:
  tail -f ~/Library/Application\ Support/io.0m1.nostui/nostui.log

[macos]
flamegraph:
  CARGO_PROFILE_RELEASE_DEBUG=true cargo flamegraph --root

samply:
  CARGO_PROFILE_RELEASE_DEBUG=true cargo build --release && samply record {{ justfile_directory() }}/target/release/nostui
