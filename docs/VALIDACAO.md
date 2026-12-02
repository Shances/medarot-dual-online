# Como reproduzir as verificações

Regra do projeto: valor esperado vem do jogo original rodando num oráculo independente, não de suposição. O que não foi medido aparece como "não testado".

| Verificação | Como reproduzir | Estado |
|---|---|---|
| Testes do host | `cd host && cargo test --lib` | 108 testes |
| Testes do launcher | `cd launcher && cargo test --lib` | 25 testes |
| Testes do servidor de sala | `cd rede && cargo test` | 8 testes |
| 4 jogadores na mesma sala | abra 4 instâncias do jogo apontando para o mesmo `servidor.txt`; use a aba Online do launcher ou o menu `Esc`; veja `docs/img/quatro-clientes.png` | feito |
| Chamadas de sistema iguais ao oráculo | comparar o log de IPC do host com o do emulador Zakuro nos primeiros quadros | feito (135 primeiras chamadas; zero "unimplemented" em 3600 quadros) |
| Código interpretado | contador do host (`quadro N ... matches`) | 0,01% em 3600 quadros; não medido em partidas longas |
| Opções gráficas não alteram o original | modo "original" + teste de isolamento | **em desenvolvimento** |
| Imagem comparada ao emulador | captura no Azahar e % de pixels diferentes | **em desenvolvimento** |

Limites conhecidos: Windows em máquina real e o `3dsrecomp.exe build` completo com o compilador portátil não foram testados; partidas competitivas longas também não.
