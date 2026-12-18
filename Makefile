# Install Prowl for the current user:   make install
# Update it to target/release/prowl:     make update
# Remove it again:                      make uninstall
# System-wide instead:                  sudo make install PREFIX=/usr

PREFIX ?= $(HOME)/.local

BIN   = $(PREFIX)/bin/prowl
DESK  = $(PREFIX)/share/applications/prowl.desktop
ICON  = $(PREFIX)/share/icons/hicolor/scalable/apps/prowl.svg

.PHONY: build install update uninstall

build:
	cargo build --release

# The menu entry's Exec gets the full path: a graphical session's PATH often lacks ~/.local/bin.
install: build
	install -Dm755 target/release/prowl $(BIN)
	install -Dm644 packaging/prowl.desktop $(DESK)
	sed -i 's|^Exec=prowl|Exec=$(BIN)|' $(DESK)
	install -Dm644 packaging/prowl.svg $(ICON)
	-update-desktop-database $(PREFIX)/share/applications
	-gtk-update-icon-cache -q -t $(PREFIX)/share/icons/hicolor
	@echo "Installed to $(PREFIX). Make sure $(PREFIX)/bin is in your PATH."

# No build: installs whatever cargo last built (install replaces it even while Prowl runs).
update:
	@test -x target/release/prowl || { echo "no target/release/prowl: run cargo build --release"; exit 1; }
	install -Dm755 target/release/prowl $(BIN)
	@echo "Updated $(BIN)."

uninstall:
	rm -f $(BIN) $(DESK) $(ICON)
	-update-desktop-database $(PREFIX)/share/applications
	-gtk-update-icon-cache -q -t $(PREFIX)/share/icons/hicolor
	@echo "Removed Prowl from $(PREFIX)."
