SPKG ?= ../../out/{spkgDefaultName}
.DEFAULT_GOAL := build
.PHONY: build pack test
# Reproducible WASM paths and hashes: see build.mk at the repository root.
include ../../build.mk
build: export RUSTFLAGS := $(WASM_RUSTFLAGS)
build:
	cargo build --locked -p compound-v2-balance-state --target wasm32-unknown-unknown --release
# Each live step needs the owner's OK: see "Live use" in AGENTS.md (Evidence).
pack: build
	mkdir -p $(dir $(SPKG))
	substreams pack substreams.yaml -o $(SPKG)
test:
	cargo test --locked -p compound-v2-balance-state
