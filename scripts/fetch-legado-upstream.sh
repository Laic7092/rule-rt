#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="${1:-$ROOT/upstream/legado}"
REPO="https://github.com/LegadoTeam/legado.git"

DIRS=(
  app/src/main/java/io/legado/app/model
  app/src/main/java/io/legado/app/help
  app/src/main/java/io/legado/app/utils
  app/src/main/java/io/legado/app/constant
  app/src/main/java/io/legado/app/data/entities
  app/src/main/java/io/legado/app/service
  app/src/main/java/io/legado/app/web
  app/src/main/java/io/legado/app/api
  app/src/test
  app/src/androidTest
  app/src/main/assets/defaultData
  app/src/main/assets/web/help/md
  modules/rhino/src
)

if [ -d "$DEST/.git" ]; then
  echo "upstream checkout already exists: $DEST"
else
  mkdir -p "$(dirname "$DEST")"
  git clone --depth 1 --filter=blob:none --sparse "$REPO" "$DEST"
fi

git -C "$DEST" sparse-checkout set "${DIRS[@]}"
echo "upstream Legado reference ready at: $DEST"
du -sh "$DEST"
