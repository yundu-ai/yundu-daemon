INSTALL_DIR ?= $(HOME)/.local/bin

.PHONY: check build install-local clean

check:
	cargo fmt --all -- --check
	cargo clippy --all-targets --all-features -- -D warnings
	cargo test --locked --all-features
	sh scripts/install.test.sh

build:
	cargo build --locked --release --bin yundu

install-local: build
	mkdir -p "$(INSTALL_DIR)"
	install -m 0755 target/release/yundu "$(INSTALL_DIR)/yundu"
	ln -sf "$(INSTALL_DIR)/yundu" "$(INSTALL_DIR)/yundu-daemon"
	@echo "Installed yundu (and yundu-daemon alias) to $(INSTALL_DIR)"
	@echo "Verify: yundu --version && yundu --json doctor --offline"

clean:
	cargo clean
