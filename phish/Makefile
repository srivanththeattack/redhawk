TARGET=redhawk-phish

.PHONY: all build clean test

all: build

build:
	cargo build --release --manifest-path rust/Cargo.toml
	mkdir -p build
	CGO_ENABLED=1 go build -o ./build/$(TARGET) .

test:
	cargo test --manifest-path rust/Cargo.toml
	cargo build --release --manifest-path rust/Cargo.toml
	CGO_ENABLED=1 go test ./core/

clean:
	rm -rf build rust/target
