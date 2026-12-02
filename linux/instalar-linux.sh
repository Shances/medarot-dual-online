#!/usr/bin/env bash
# Instala o Medarot Dual Online no Linux: dependências, 3dsrecomp, launcher, host e servidor.
# Uso:  ./instalar-linux.sh [caminho/do/dump.3ds]
#   - com o caminho do dump, só confere o SHA-256 (o dump em si é preparado pelo launcher, na aba Jogar).
# Variáveis: PREFIXO (padrão ~/.local/share/medarot-dual-online), SEM_APT=1 (não instalar pacotes do sistema).
# Seguro para rodar de novo: só refaz o que mudou.
set -euo pipefail

AQUI="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RAIZ="$(cd "$AQUI/.." && pwd)"
PREFIXO="${PREFIXO:-$HOME/.local/share/medarot-dual-online}"
SHA256_ESPERADO="$(grep -o '"sha256": *"[0-9a-f]*"' "$RAIZ/manifesto.json" | grep -o '[0-9a-f]\{64\}')"

msg() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }
erro() { printf '\033[1;31mErro:\033[0m %s\n' "$*" >&2; exit 1; }

# 1) conferir o dump (opcional)
if [ "${1:-}" != "" ]; then
  [ -f "$1" ] || erro "arquivo não encontrado: $1"
  msg "Conferindo o dump (pode levar alguns segundos)"
  obtido="$(sha256sum "$1" | cut -d' ' -f1)"
  if [ "$obtido" != "$SHA256_ESPERADO" ]; then
    echo "SHA-256 esperado: $SHA256_ESPERADO"
    echo "SHA-256 obtido:   $obtido"
    erro "este não é o dump suportado (Medarot Dual - Kuwagata Ver. (Japan)). Outras versões não funcionam."
  fi
  echo "Dump confere com o suportado."
fi

# 2) pacotes do sistema (Debian/Ubuntu/Mint)
if [ -z "${SEM_APT:-}" ] && command -v apt-get >/dev/null 2>&1; then
  msg "Instalando dependências do sistema (pede a senha do sudo)"
  sudo apt-get update
  sudo apt-get install -y build-essential pkg-config cmake clang git curl \
    libasound2-dev libudev-dev libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev \
    libxrandr-dev libxi-dev libvulkan-dev mesa-vulkan-drivers libgl1-mesa-dev
else
  echo "Pulando pacotes do sistema (SEM_APT=1 ou distribuição sem apt): instale um compilador C, git, cmake, clang e as bibliotecas de desenvolvimento de ALSA, udev, xkbcommon, Wayland/X11 e Vulkan."
fi

# 3) Rust
if ! command -v cargo >/dev/null 2>&1; then
  msg "Instalando o Rust (rustup)"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi

mkdir -p "$PREFIXO/bin" "$PREFIXO/src"

# 4) 3dsrecomp (recompilador, MIT) — baixado e compilado na sua máquina
msg "Compilando o 3dsrecomp"
if [ ! -d "$PREFIXO/src/3dsrecomp/.git" ]; then
  git clone --depth 1 https://github.com/fearkov/3dsrecomp.git "$PREFIXO/src/3dsrecomp"
else
  git -C "$PREFIXO/src/3dsrecomp" pull --ff-only || true
fi
( cd "$PREFIXO/src/3dsrecomp" && cargo build --release )
install -m 755 "$PREFIXO/src/3dsrecomp/target/release/3dsrecomp" "$PREFIXO/bin/3dsrecomp"

# 5) nosso código: launcher, host e servidor de sala
msg "Compilando o launcher"
( cd "$RAIZ/launcher" && cargo build --release )
install -m 755 "$RAIZ/launcher/target/release/medarot-launcher" "$PREFIXO/bin/medarot-launcher"

msg "Compilando o host (o jogo)"
( cd "$RAIZ/host" && cargo build --release )
install -m 755 "$RAIZ/host/target/release/medarot-host" "$PREFIXO/bin/medarot-host"

msg "Compilando o servidor de salas"
( cd "$RAIZ/rede" && cargo build --release )
install -m 755 "$RAIZ/rede/target/release/sala-medarot" "$PREFIXO/bin/sala-medarot"
install -m 755 "$RAIZ/rede/target/release/lista_salas" "$PREFIXO/bin/lista_salas"

# 6) rotas automáticas do lobby e atalho de início
mkdir -p "$PREFIXO/bin/rotas"
cp "$RAIZ"/launcher/ref/rotas/*.replay "$PREFIXO/bin/rotas/"
install -m 755 "$AQUI/iniciar.sh" "$PREFIXO/iniciar.sh"
if [ -f "$RAIZ/servidor.txt" ]; then install -m 644 "$RAIZ/servidor.txt" "$PREFIXO/bin/servidor.txt"; fi

msg "Pronto!"
echo "Para jogar:   $PREFIXO/iniciar.sh"
echo "Na aba Jogar, escolha o seu dump (.3ds); a primeira preparação leva alguns minutos."
echo "Para jogar online, crie um arquivo servidor.txt com o endereço da sala (host:porta) em $PREFIXO/bin/."
