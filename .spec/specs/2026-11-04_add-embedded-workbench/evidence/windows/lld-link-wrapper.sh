#!/bin/sh
if [ "$1" = '-flavor' ]; then
  exec /Users/wangwei/.rustup/toolchains/1.98.1-aarch64-apple-darwin/lib/rustlib/aarch64-apple-darwin/bin/rust-lld "$@"
fi
exec /Users/wangwei/.rustup/toolchains/1.98.1-aarch64-apple-darwin/lib/rustlib/aarch64-apple-darwin/bin/rust-lld -flavor link "$@"
