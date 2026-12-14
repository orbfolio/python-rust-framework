#!/usr/bin/env bash
# Copies the template service: scripts/new-service.sh orders  ->  services/orders (crate `orders`).
# Then remove or replace modules/todos (and its lines in state.rs, config.rs, modules/mod.rs,
# routes.rs and tests/).
set -euo pipefail
cd "$(dirname "$0")/.."

name="${1:-}"
[[ "$name" =~ ^[a-z][a-z0-9-]*$ ]] || { echo "usage: $0 <name> (lowercase, digits, dashes)" >&2; exit 2; }
dest="services/$name"
[[ -e "$dest" ]] && { echo "$dest already exists" >&2; exit 1; }
snake="${name//-/_}"

mkdir -p "$dest"
cp -r services/example-api/Cargo.toml services/example-api/src services/example-api/tests "$dest/"
grep -rlE 'example-api|example_api' "$dest" | xargs sed -i "s/example-api/$name/g; s/example_api/$snake/g"
sed -i "s/^description = .*/description = \"$name service on prf-core.\"/" "$dest/Cargo.toml"

echo "created $dest"
echo "  cargo test -p $name"
echo "  make dev SERVICE=$name"
echo "  make new-module SERVICE=$name NAME=<feature>"
