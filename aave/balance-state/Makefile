SPKG ?= ../../out/{spkgDefaultName}
.DEFAULT_GOAL := build
.PHONY: build pack test
# Reproducible WASM paths and hashes: see build.mk at the repository root.
include ../../build.mk
build: export RUSTFLAGS := $(WASM_RUSTFLAGS)
build:
	cargo build --locked -p aave-balance-state --target wasm32-unknown-unknown --release
pack: build
	mkdir -p $(dir $(SPKG))
	substreams pack substreams.yaml -o $(SPKG)
test:
	cargo test --locked -p aave-balance-state
