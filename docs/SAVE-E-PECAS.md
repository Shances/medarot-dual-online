# Save e liberação de peças

Layout do arquivo `all.dat` (24.472 bytes, assinatura `MDJ0807a` em UTF-16LE), descoberto por comparação de saves e confirmado com edições de um byte.

| Dado | Offset | Formato |
|---|---:|---|
| Nome do jogador | `0x7C..0x8F` | UTF-16LE, terminado em NUL, 9 caracteres úteis |
| Peças | base `0x11B0` | `base + ID × 0x14 + categoria × 5`; categoria 0 cabeça, 1 braço direito, 2 braço esquerdo, 3 pernas; primeiro byte = quantidade |
| Medalhas | base `0x1CB4` | 12 registros de 4 bytes; primeiro byte |
| Medálias | base `0x1CE4` | 41 registros de 4 bytes; primeiro byte |

IDs de peça válidos: `2..=0x47` e `0x49..=0x87` (133 por categoria).

## "Jogar online com todas as peças liberadas"
1. O host cria uma cópia do seu save em uma pasta irmã com sufixo `-online` (o seu save normal não é tocado).
2. Nessa cópia, toda quantidade `0` de peça, medalha e medália vira `1`. Nunca diminui o que já existe; repetir dá o mesmo resultado.
3. O host passa a gravar nessa pasta e aplica o mesmo ajuste à cópia do save que o jogo já carregou na memória.
4. Prova: a tela de dados do jogo passa a mostrar 12 medalhas, 41 medálias e 133 de cada peça.

Aviso: trocar o save inteiro na memória deixou o jogo preso numa tela branca; só subir os bytes de posse funciona.

## Apelido
O nome do jogador no save é o apelido do menu `Esc`. O jogo só mostra letras e símbolos ASCII, no máximo 9.
