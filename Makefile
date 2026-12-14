SERVICE ?= example-api
PORT    ?= 8000
VENV    ?= .venv
PY      := $(VENV)/bin/python

.PHONY: help venv build release test test-rust test-gateway lint fmt dev run-rust docker new-service new-module

help:  ## list targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-14s %s\n", $$1, $$2}'

venv:  ## python venv with the uvicorn wrapper's requirements and pytest
	python3 -m venv $(VENV) && $(PY) -m pip install -q -r requirements-dev.txt

build:  ## debug build of every crate
	cargo build --workspace

release:  ## optimized binary of SERVICE
	cargo build --release -p $(SERVICE)

test: test-rust test-gateway  ## every test

test-rust:  ## unit + in-process HTTP tests
	cargo test --workspace --all-features

test-gateway: build  ## uvicorn app.main:app -> real binary, end to end
	RUST_BACKEND_BIN=$(CURDIR)/target/debug/$(SERVICE) $(PY) -m pytest tests -q

lint:  ## rustfmt check + clippy (warnings are errors)
	cargo fmt --all --check
	cargo clippy --workspace --all-features --all-targets -- -D warnings

fmt:  ## format Rust code
	cargo fmt --all

dev:  ## build SERVICE, then serve it behind uvicorn on PORT
	cargo build -p $(SERVICE)
	RUST_BACKEND_BIN=$(CURDIR)/target/debug/$(SERVICE) $(VENV)/bin/uvicorn app.main:app --host 0.0.0.0 --port $(PORT)

run-rust:  ## SERVICE alone, no gateway (PORT)
	PORT=$(PORT) cargo run -p $(SERVICE)

docker:  ## image of SERVICE
	docker build --build-arg SERVICE=$(SERVICE) -t $(SERVICE) .

new-service:  ## make new-service NAME=orders
	scripts/new-service.sh $(NAME)

new-module:  ## make new-module SERVICE=orders NAME=invoices
	scripts/new-module.sh $(SERVICE) $(NAME)
