# Menu de opções (Esc) — janela GPU

Feito em 01/12/2026. O Gemini escreveu o módulo (`menu.rs`, `fonte_menu.rs`, `config_jogo.rs`) até bater a cota; o Claude declarou os módulos, ligou à janela e ao laço de apresentação, corrigiu as teclas e escreveu os testes.

## Como usar
- **Esc** abre e fecha o menu. Com o menu aberto o jogo continua rodando, mas **não recebe nenhuma entrada** (teclado, mouse e controle ficam só no menu).
- Setas: navegar e ajustar. **Enter ou X**: confirmar. **Z, Backspace ou Esc**: voltar (as teclas seguem o jogo: X = A, Z = B).
- Mouse: passar o cursor seleciona, clicar ajusta.
- **Sair do jogo** pede confirmação (o padrão é "Não").
- F2, F3, F11, F12 e Tab continuam funcionando como antes.

## Itens
| Item | Quando vale |
|---|---|
| Resolução interna (1x–4x) | **ao vivo** (desde 02/12/2026) |
| Filtro (nenhum, suave, nítido, fxaa, supersampling) | ao vivo |
| Nitidez (0 a 1, passo 0,1) | ao vivo |
| Layout (empilhado, lado a lado, topo grande, única) | ao vivo |
| Miniatura da tela de baixo | ao vivo |
| Interpolação 60 FPS | **ao vivo** (desde 02/12/2026) |
| Volume (0 a 100%) | ao vivo |
| Tela cheia | ao vivo |
| Voltar ao jogo / Sair do jogo | — |

## Configuração
- Arquivo `config.toml` no mesmo formato do launcher (`dirs::config_dir()/medarot-port/config.toml`). Flag `--config <arquivo>` escolhe outro.
- Precedência: **flag na linha de comando > config.toml > padrão interno**. Cada mudança no menu é gravada na hora.
- Flags novas: `--config`, `--tela-cheia`, `--sem-tela-cheia`, `--sem-interpolar`, `--abrir-menu-no-quadro N`, `--menu-item K` (as duas últimas servem para capturas de prova sem janela).

## Como foi verificado (01/12/2026)
- `cargo build --release --offline`: ok. `cargo test --offline --lib`: **89 testes passam** (8 do menu: Esc, navegação, limites, confirmação de saída, ida e volta do config, precedência).
- Captura sem janela e sem som, com o menu aberto no quadro 600: `testes_execucao/menu_aberto.png` (texto em português com acentos, avisos "vale na próxima abertura").

## NÃO testado
- Janela real com teclado e mouse (sem display neste ambiente): a ligação das teclas e do clique ao menu foi escrita e compila, mas ninguém a usou ao vivo ainda.
- Efeito ao vivo do filtro, da nitidez e do volume na janela real (o código chama `set_scaling`, `set_sharpness` e `audio.set_volume`).
- Tela cheia pelo menu.
- Nada disso foi exercitado com o launcher; o launcher ainda não passa `--config`.

## Atalho do painel (02/12/2026)
Mostra/esconde o painel da tela de baixo (o antigo Tab). Dois campos no `config.toml`:
- `atalho_painel_tecla` (padrão `"Tab"`): `Tab`, `F1`, `F4`, `F8`, `F9`, `F10`, `CapsLock`, `Espaco`, `Home`, `End`, `Insert`, `Delete`, `PageUp`, `PageDown`, `Crase`, `Shift`, `Ctrl`; qualquer outro nome desliga.
- `atalho_painel_botao` (padrão `"Start"`): `Start`, `Select`, `L1`, `R1`, `L2`, `R2`, `L3`, `R3`, `Mode`; `nenhum` desliga. **O botão escolhido não chega ao jogo** (com Start, o Start do 3DS fica sem uso).
- O menu do Esc preserva os dois valores ao gravar. Ainda não há item no menu para trocá-los (edição pelo arquivo).
- Provas: `cargo test --offline --lib` 91 ok; launcher 19+1 ok. NÃO testado com controle e janela reais.

## Modo de edição do painel (02/12/2026)
**F8** liga/desliga (só na tela única; o título da janela mostra a cena e as dicas). Com ele ligado:
- o painel da tela de baixo aparece inteiro e opaco, e o topo escurece (sinal de que está editando); o clique **não** toca o jogo;
- **botão esquerdo** dentro do painel: arrasta e move; **cantos** (até 28 px): arrastam e redimensionam, mantendo 4:3 e o canto oposto fixo;
- **Delete**: restaura a regra padrão da cena atual; **F8**: sai.
- Cada cena guarda o próprio lugar e tamanho em `~/.config/medarot-port/layout.toml` (grava ao soltar o mouse). O arrastar com o botão direito e Ctrl+roda continuam valendo.
- Recortes (cenas que usam pedaços da tela de baixo) ficam fora do modo: ele mostra o painel inteiro. Segunda etapa: mover cada recorte.
- Provas: `cargo test --offline --lib` 93 ok (alças e redimensionamento com canto fixo). NÃO testado na janela real.

### Atualização 02/12/2026 (módulos soltos, sem HUD)
- **Cada recorte é um módulo editável.** Nas cenas com recortes (oficina, menu, lobby, sala) o F8 agora mostra os recortes (não o painel inteiro): arraste cada um, e pelos cantos mude o tamanho de cada um (proporção da origem mantida). O cursor vira "mover" ou "redimensionar" conforme o que o clique vai pegar (dica de seleção).
- Cenas sem recortes seguem editando o painel inteiro. **Delete** restaura a cena (painel e recortes) à regra padrão.
- Tudo grava ao soltar o mouse em `layout.toml` (seção `[cena]`, linhas `recorte = "..."`). Fica na conta/pasta de configuração de cada pessoa (`~/.config/medarot-port/`; `MEDAROT_LAYOUT` aponta outro arquivo).
- **HUD próprio da batalha desligado** (`hud_batalha::HUD_LIGADO = false`); na batalha o painel fica visível (canto superior esquerdo, 0,35) e editável.
- Testes: 97 ok (inclui ida e volta de recorte editado e restauração). NÃO testado na janela real.

## Dithering (02/12/2026)
- Efeito de dithering ordenado (matriz Bayer 8x8, a mesma ideia do `TiltDither.fx`) aplicado no shader de apresentação (`vendor/zakuro-gpu/shaders/present.frag`, recompilado com `glslc`), **só na tela de cima** (onde ficam os modelos 3D). A matriz fica presa aos pixels da janela (não "anda" com a imagem) e a célula cresce com a altura da janela (1 px em 540p, 2 em 1080p).
- Níveis por canal: **leve** 32, **médio** 16 (padrão), **forte** 8, ou **desligado**.
- Esc → "Dithering (modelos 3D)" (ao vivo, grava no config) ou `dithering = "medio"` no `config.toml`. O menu passou a ter 11 itens.
- Limite: é um pós-processo da tela de cima inteira, então o texto e as barras da própria tela de cima também recebem o efeito; não separa "só modelo". Para isso seria preciso uma máscara por profundidade.
- Provas: 99 testes ok; shader compila (`glslc`), pipeline Vulkan sobe sem erro e o item aparece no menu (captura em Xvfb com lavapipe). O visual do efeito em jogo real NÃO foi visto.

## Resolução e interpolação ao vivo (02/12/2026)
- Mudar **Resolução interna** (1x a 4x) ou **Interpolação 60 FPS** no Esc vale na hora, sem reabrir. Todo ajuste do menu continua gravado no `config.toml` assim que muda; ao reabrir o jogo, os valores salvos são os iniciais.
- Como a resolução troca: a thread do jogo escreve de volta à memória do guest tudo que a GPU desenhou (`Gpu::rescale_hardware_renderer`, vendor `zakuro-gpu/src/lib.rs`), recria o renderizador na nova escala (as superfícies relêem a memória no próximo uso) e mantém a interpolação. Há um soluço curto (cache de pipelines do disco).
- Prova sem janela: `MEDAROT_TROCAR_RES=quadro:escala[:interpolar 0/1]` faz a mesma troca num quadro. Oficina 1x→3x no quadro 3000 saiu igual ao 3x direto; interpolação desligada e ligada ao vivo ok (RTX 3060). Janela real com o menu NÃO foi testada.

## Widescreen (02/12/2026)
- Item **Widescreen (tela de cima)** no Esc: desligado, 16:9 ou 21:9. Vale ao vivo e fica no `config.toml` (`widescreen = "16:9"`, padrão 16:9). Flags `--widescreen[=L:A]` e `--sem-widescreen` ainda vencem o arquivo.
- Como funciona (do experimento W): o 3D da tela de cima é comprimido na horizontal e a apresentação estica de volta, então o campo de visão cresce sem deformar; o 2D fica ancorado nas bordas. Ao trocar, a janela refaz a largura da tela de cima e o painel/recortes se reposicionam.
- Antes só o `jogar.sh` ligava o widescreen; os atalhos da área de trabalho (`jogar_gpu*.sh`) não, por isso as faixas pretas.
- `jogar_gpu.sh` agora grava `gravacoes/<sessão>.tempo.csv` (intervalo entre quadros apresentados) para diagnosticar travadas.

## Infravermelho (ir:USER) e a batalha em dupla (02/12/2026)
- Numa batalha em dupla o dono escolheu uma opção que usa o IR do 3DS (comunicação por infravermelho). O jogo pediu `ir:USER` (InitializeIrnopShared, 0x0018), o host respondia "não implementado", o jogo chamou o `err:f` e ficou parado.
- Agora `ir:USER`/`ir:u`/`ir:rst` respondem sucesso sem conexão (comando novo é registrado uma vez no log). O jogo deve ficar esperando um amigo que não vem, com a opção de cancelar. Não testado na tela real.
