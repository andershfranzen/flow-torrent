PREFIX ?= $(HOME)/.local

.PHONY: build test gui-test queue-test perf-test download-test install
build:
	cargo build --locked --release

test:
	cargo test --locked --release
	cargo clippy --locked --release --all-targets -- -D warnings
	cargo fmt --check
	desktop-file-validate share/flow.desktop

download-test:
	cargo test --locked --release download_benchmark -- --ignored --nocapture

gui-test: queue-test
gui-test: GTK_TEST = dashboard
queue-test: GTK_TEST = queue_dispatch
perf-test: GTK_TEST = transfer_list_benchmark
gui-test queue-test perf-test:
	@tmp=$$(mktemp -d) || exit 1; trap 'rm -rf "$$tmp"' EXIT; \
	GTK_A11Y=none GSK_RENDERER=cairo GDK_BACKEND=x11 XDG_DATA_HOME="$$tmp" XDG_RUNTIME_DIR="$$tmp" \
	dbus-run-session -- xvfb-run -a -s '-screen 0 1240x850x24' \
	cargo test --locked --release $(GTK_TEST) -- --ignored --nocapture

install: build
	install -Dm755 target/release/flow "$(DESTDIR)$(PREFIX)/bin/flow"
	install -Dm644 share/flow.svg "$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/flow.svg"
	install -Dm644 share/flow.desktop "$(DESTDIR)$(PREFIX)/share/applications/io.flowtorrent.Flow.desktop"
	update-desktop-database "$(DESTDIR)$(PREFIX)/share/applications"
