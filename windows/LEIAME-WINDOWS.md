# Windows

1. Baixe `Medarot-Dual-Online.zip` na página de **Releases** e descompacte numa pasta (por exemplo `C:\Medarot`). Já vem com o compilador C portátil; não precisa instalar nada.
2. Abra `medarot-launcher.exe`, aba **Jogar**, clique em **Escolher dump (.3ds)** e selecione o seu arquivo. A primeira preparação gera a biblioteca do jogo e leva alguns minutos.
3. **Jogar** abre o jogo. A aba **Online** lista as salas; o endereço do servidor vem do `servidor.txt` que acompanha o zip.
4. Dentro do jogo, `Esc` abre o menu: **Apelido**, **Jogar online com o meu save** e **Jogar online com todas as peças liberadas**.

Confira o hash do seu dump antes (PowerShell): `Get-FileHash "arquivo.3ds" -Algorithm SHA256` e compare com o `manifesto.json`.

Só o dump **Medarot Dual – Kuwagata Ver. (Japan)** é suportado. O jogo não vem no zip.
