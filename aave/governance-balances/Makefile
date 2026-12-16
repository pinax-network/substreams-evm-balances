.DEFAULT_GOAL := build
.PHONY: build pack test
include ../../build.mk
build: export RUSTFLAGS := $(WASM_RUSTFLAGS)
build:
	cargo build --locked -p aave-governance-balances --target wasm32-unknown-unknown --release
pack: build
	mkdir -p ../../out
	substreams pack substreams.yaml -o ../../out/{spkgDefaultName}
test:
	cargo test --locked -p aave-governance-balances
