# Builds and installs FerroFiles, for this user by default:
#   make install                          into ~/.local
#   sudo make install PREFIX=/usr/local   for everybody (run `make` first)
#   make uninstall                        removes exactly those files
PREFIX ?= $(HOME)/.local
DESTDIR ?=
ID := io.github.marius_27.FerroFiles
ROOT := $(DESTDIR)$(PREFIX)
CARGO_FLAGS ?= --locked
TARGET := $(or $(CARGO_TARGET_DIR),target)

BIN := $(ROOT)/bin/ferrofiles
DESKTOP := $(ROOT)/share/applications/$(ID).desktop
METAINFO := $(ROOT)/share/metainfo/$(ID).metainfo.xml
ICON := $(ROOT)/share/icons/hicolor/scalable/apps/$(ID).svg
SYMBOLIC := $(ROOT)/share/icons/hicolor/symbolic/apps/$(ID)-symbolic.svg
LICENSE := $(ROOT)/share/licenses/$(ID)/LICENSE

.PHONY: build install install-files uninstall

build:
	cargo build --release $(CARGO_FLAGS)

# Always the current sources, except under sudo: root should not compile, and
# installs what `make` built before.
install:
	@if [ "$$(id -u)" != 0 ]; then $(MAKE) build; \
	elif [ ! -x $(TARGET)/release/ferrofiles ]; then \
		echo 'Run "make" first, without sudo.' >&2; exit 1; fi
	$(MAKE) install-files

install-files:
	install -Dm755 $(TARGET)/release/ferrofiles "$(BIN)"
	install -Dm644 data/$(ID).desktop "$(DESKTOP)"
	install -Dm644 data/$(ID).metainfo.xml "$(METAINFO)"
	install -Dm644 data/$(ID).svg "$(ICON)"
	install -Dm644 data/$(ID)-symbolic.svg "$(SYMBOLIC)"
	install -Dm644 LICENSE "$(LICENSE)"

# Settings in ~/.config/ferrofiles and ~/.local/state/ferrofiles are kept.
uninstall:
	rm -f "$(BIN)" "$(DESKTOP)" "$(METAINFO)" "$(ICON)" "$(SYMBOLIC)" "$(LICENSE)"
	-rmdir "$(ROOT)/share/licenses/$(ID)"
