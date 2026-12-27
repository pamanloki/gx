PREFIX ?= /usr/local
BIN := target/release/gx

.PHONY: all install uninstall test clean
all: $(BIN)

$(BIN): Cargo.toml $(wildcard src/*.rs)
	cargo build --release

install: $(BIN)
	install -Dm755 $(BIN) $(DESTDIR)$(PREFIX)/bin/gx

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/gx

test:
	cargo test

clean:
	cargo clean
