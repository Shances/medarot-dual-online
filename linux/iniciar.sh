#!/usr/bin/env bash
# Abre o launcher do Medarot Dual Online (abas Jogar e Online).
PREFIXO="${PREFIXO:-$HOME/.local/share/medarot-dual-online}"
export PATH="$PREFIXO/bin:$PATH"
exec "$PREFIXO/bin/medarot-launcher" "$@"
