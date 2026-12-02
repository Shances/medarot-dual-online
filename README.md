# Medarot Dual Online (port nativo para PC)

Versão nativa para **Linux e Windows** do *Medarot Dual – Kuwagata Ver.* (Nintendo 3DS), com **jogo online para até 4 pessoas** por uma sala hospedada em servidor próprio. É um projeto de fã, feito para aprender como o jogo funciona e deixar as partidas entre amigos o mais bonitas possível. O objetivo seguinte é o *Girls Mission*.

> **Este repositório não contém o jogo.** Nenhum arquivo, imagem, áudio, código gerado ou biblioteca do jogo está aqui. Você precisa do **seu próprio dump** de um cartucho que você possui. Não peça nem indique onde baixar o jogo.

![Quatro jogadores (Teste1 a Teste4) na mesma sala, cada um numa janela](docs/img/quatro-clientes.png)

> 🎬 *Vídeo de apresentação (2 a 3 minutos): link na primeira Release, quando ficar pronto.*

## O que é

- Um **recompilador**: o programa [`3dsrecomp`](https://github.com/fearkov/3dsrecomp) lê o **seu** dump no seu computador e gera uma biblioteca nativa. Nada disso é distribuído; cada pessoa gera a sua.
- Um **host** em Rust (`medarot-host`) que roda essa biblioteca, com janela por GPU (Vulkan), 60 FPS interpolados, filtros, tela cheia e **menu de opções no `Esc`**. Usa as bibliotecas do [Zakuro](https://github.com/fearkov/zakuro) (MIT).
- Um **servidor de sala** (`sala-medarot`) que só repassa pacotes entre os jogadores, sem olhar o conteúdo.
- Um **launcher** com abas **Jogar** e **Online**: prepara o dump, lista as salas abertas, cria sala (com senha) e entra.

## Como funciona (arquitetura)

É uma **recompilação estática** (o que o meio de recompilação chama de "Tier 2"), com uma camada de sistema por cima:

```
seu .3ds ──► 3dsrecomp ──► C gerado ──► biblioteca nativa (.so / .dll)
                                              │
                                  medarot-host (Rust) ◄── nossa camada que faz o papel do sistema do 3DS:
                                  memória, serviços, vídeo (Vulkan), som, save, rede (UDS) e menu Esc
```

- **O código do jogo não foi reescrito.** A batalha, a oficina e as missões rodam pelo código original traduzido (na análise: 17.803 funções, 95,1% do código, 132.705 pontos de entrada).
- **O que é nosso:** o host, o launcher, o servidor de sala e a camada que imita os serviços do 3DS (rede UDS, save, vídeo, som).
- **Não é um port reescrito em outra engine.** O *Arena Medarot* (um jogo novo em Godot) é outro projeto, separado deste.

## Como validamos

| O quê | Como | Estado |
|---|---|---|
| O host chama o sistema como o original | comparação das chamadas de sistema (IPC) com o emulador Zakuro, como oráculo | feito na fase 2b; **135 primeiras chamadas iguais**, zero "unimplemented" nos primeiros 3600 quadros |
| Quanto código é interpretado em vez de recompilado | contador do host | **0,01% em 3600 quadros**; não medido em partidas longas |
| Opções gráficas não alteram o jogo | modo "original" + teste de isolamento (liga e desliga cada opção e compara a imagem byte a byte) | **em desenvolvimento** |
| Imagem igual à do emulador | captura no Azahar e % de pixels diferentes | **em desenvolvimento** (o 3D é renderizado de formas diferentes; não prometemos 100%) |
| Rede | 4 clientes reais na mesma sala, 2 salas ao mesmo tempo | feito; testes automáticos do servidor (8) e do host (108) |

Regra do projeto: valores esperados vêm do jogo original rodando num oráculo independente, e não de suposição. O que não foi medido aparece como "não testado".

## Qual dump funciona

Só foi testado com este dump, o **Kuwagata Ver. (a versão do Rokusho)**, japonês:

| Campo | Valor |
|---|---|
| Nome | `Medarot Dual - Kuwagata Ver. (Japan).3ds` |
| Tamanho | 536.870.912 bytes (512 MiB) |
| Title ID | `000400000009F000` |
| SHA-1 | `22e0d1f8de8651cb684f8131d9ebf3a05f385ff7` |
| SHA-256 | `b756f3a41d7c92a17d2f6db83f8d712661bc0c6d60121b831a16e25fa237be9a` |
| MD5 | `9d46d822a8e7a44d46b818773faa06f4` |

O launcher e o instalador conferem esses hashes antes de começar (`manifesto.json`). Confira o seu: `sha1sum "Medarot Dual - Kuwagata Ver. (Japan).3ds"` (Linux) ou `certutil -hashfile "arquivo.3ds" SHA1` (Windows). **Outras versões (Kabuto Ver., outras regiões ou dumps alterados) não são suportadas** e provavelmente não funcionam, porque o recompilador usa endereços específicos deste executável.

## Instalar

### Windows

1. Baixe `Medarot-Dual-Online.zip` em **Releases** e descompacte numa pasta (por exemplo `C:\Medarot`). Já vem com o compilador C portátil; não é preciso instalar nada.
2. Abra `medarot-launcher.exe` → **Escolher dump (.3ds)** → selecione o seu arquivo. O launcher extrai e gera a biblioteca do jogo (alguns minutos, só na primeira vez).
3. Pronto: **Jogar** abre o jogo; a aba **Online** abre a lista de salas. Detalhes em [`windows/LEIAME-WINDOWS.md`](windows/LEIAME-WINDOWS.md).

### Linux

**Pronto:** baixe `Medarot-Dual-Online-Linux.tar.gz` em **Releases**, extraia, instale `build-essential` e rode `./iniciar.sh` (detalhes no `LEIAME.md` do pacote). Ou compile tudo na sua máquina:

```bash
git clone https://github.com/Shances/medarot-dual-online
cd medarot-dual-online/linux
./instalar-linux.sh "/caminho/do/Medarot Dual - Kuwagata Ver. (Japan).3ds"   # o caminho é opcional: só confere o hash
~/.local/share/medarot-dual-online/iniciar.sh
```

O script instala as dependências (Debian/Ubuntu/Mint), o Rust, compila o `3dsrecomp`, o launcher, o host e o servidor de salas na sua máquina, e confere o hash do dump. Depois, na aba **Jogar** do launcher, escolha o dump; a primeira preparação leva alguns minutos. Para a aba **Online**, crie o arquivo `servidor.txt` (uma linha, `host:porta`) em `~/.local/share/medarot-dual-online/bin/`. Testado em Linux Mint; outras distribuições podem precisar instalar os pacotes à mão (`SEM_APT=1`).

## Jogar online

1. Abra o jogo e aperte **`Esc`**.
2. Em **Apelido (seu nome online)** tecle Enter, digite o nome (até 9 letras, sem acento) e Enter de novo. Ele vale no jogo e na sala.
3. Escolha uma das duas opções:
   - **Jogar online com o meu save**: usa o seu progresso.
   - **Jogar online com todas as peças liberadas**: usa uma **cópia separada** do seu save, com todas as peças, medalhas e medálias, para partidas competitivas. O seu progresso normal não é alterado.
4. O botão *Story* do título passa a abrir o **通信対戦** (batalha por comunicação). Um jogador cria a sala (**ぼしゅう**) e os outros procuram (**さがす**).

![Menu de opções com Apelido e as duas opções online](docs/img/menu-esc.png)

Pela aba **Online** do launcher é mais direto: o jogo abre sozinho já na tela certa.

![Launcher, aba Online](docs/img/launcher-online.png)
![Tela de dados com tudo liberado](docs/img/tela-dados-liberada.png)

## Salas e servidor

O endereço do servidor fica no arquivo **`servidor.txt`** (uma linha, `host:porta`) ao lado do launcher e do host; ele **não vai para o Git**. Quem organiza o grupo cria o arquivo e distribui junto com o zip; sem ele, o padrão é `127.0.0.1:24873`. Para hospedar o seu servidor:

```bash
cargo run --release -p sala-medarot -- --porta 24873 --nome "Minha sala" --max 4
```

Cada sala aceita de 2 a 4 pessoas, com senha opcional, e some quando o último jogador sai. A lista de salas abertas: `lista_salas host:porta`. Libere a porta TCP no firewall.

## Estado atual

- Funciona: batalha local, oficina, missões, **sala online com 4 jogadores** (testado), menu `Esc`, apelido, save separado.
- **Não testado:** Windows em máquina real; o `3dsrecomp.exe build` completo com o compilador portátil; partidas competitivas longas.
- Conhecido: o nome aceita só letras e símbolos sem acento (a fonte do jogo não os tem).

## Estrutura do repositório

<a id="estrutura"></a>

```
medarot-dual-online/
├── README.md
├── LICENSE                      MIT (nosso código)
├── AGENTS.md                    regras para pessoas e IAs que mexerem no código
├── manifesto.json               hashes do dump suportado (o instalador confere)
├── .gitignore                   bloqueia .3ds, .so, .dll, saida_c, saves, target e servidor.txt
├── docs/
│   ├── img/                     prints usadas neste README
│   ├── PROTOCOLO-SALA.md        como o servidor de sala conversa (formato dos pacotes)
│   └── SAVE-E-PECAS.md          layout do save e como a liberação de peças funciona
├── linux/                       <- Linux
│   ├── instalar-linux.sh        instala dependências, compila 3dsrecomp, launcher, host e servidor; confere o hash
│   └── iniciar.sh               abre o launcher
├── windows/                     <- Windows
│   └── LEIAME-WINDOWS.md        passo a passo (o pacote vem na Release: Medarot-Dual-Online.zip)
├── host/                        medarot-host (Rust): janela GPU, menu Esc, apelido, save separado
│   ├── src/
│   ├── ref/abi/                 ABI do 3dsrecomp (MIT)
│   └── vendor/                  Zakuro (MIT) + LICENSE-zakuro-MIT
├── launcher/                    medarot-launcher (egui): abas Jogar e Online
│   └── ref/000400000009F000.hints   endereços de código (sem conteúdo do jogo)
└── rede/                        sala-medarot (servidor) e lista_salas
```

## Documentação

- [`docs/PROTOCOLO-SALA.md`](docs/PROTOCOLO-SALA.md): como o servidor de sala conversa.
- [`docs/SAVE-E-PECAS.md`](docs/SAVE-E-PECAS.md): layout do save e a liberação de peças.
- [`docs/VALIDACAO.md`](docs/VALIDACAO.md): como cada verificação acima é reproduzida.
- [`AGENTS.md`](AGENTS.md): regras para quem (pessoa ou IA) for mexer no código.

## Aviso legal

"Abandonware" não é licença. Este projeto não distribui o jogo, nem código gerado a partir dele, nem bibliotecas derivadas dele; cada pessoa precisa usar **o seu próprio dump** de um cartucho que possui, e a responsabilidade de obtê-lo legalmente é dela. O repositório contém só código escrito por nós (e as dependências MIT listadas abaixo) e uma lista de endereços de código (`.hints`), sem conteúdo do jogo. Isto não é aconselhamento jurídico.

## Créditos e licença

- Projeto de fã, sem vínculo com Natsume/Imagineer, Nintendo ou os detentores da franquia Medarot. *Medarot* é marca de seus donos.
- [`3dsrecomp`](https://github.com/fearkov/3dsrecomp) e [Zakuro](https://github.com/fearkov/zakuro): MIT, de fearkov. O emulador HLE vendorizado fica em `host/vendor/` com a licença original (`LICENSE-zakuro-MIT`).
- Nosso código: **MIT** (ver `LICENSE`).
- Não pedimos nem damos apoio à pirataria.
