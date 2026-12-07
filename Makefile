.PHONY: publish
publish:
	cargo package --workspace --allow-dirty
	cargo package --workspace --list --allow-dirty
	cargo publish --workspace --dry-run --allow-dirty
