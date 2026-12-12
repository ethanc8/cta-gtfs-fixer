# Thin wrapper over the pixi tasks.
.PHONY: build test fix check lint
build: ; pixi run build
test: ; pixi run test
fix: ; pixi run fix
check: ; pixi run check
lint: ; pixi run lint
