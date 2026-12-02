# Protocolo da sala

O servidor `sala-medarot` não conhece o jogo: ele só repassa os pacotes de rede do 3DS (serviço UDS, `nwm::UDS`) entre os jogadores de uma mesma sala. Cada jogador recebe um endereço de rede virtual (MAC `02:5A:4B:xx:xx:xx`) e o servidor entrega cada pacote ao destino, ou a todos no caso de broadcast.

## Transporte
- TCP, porta padrão **24873**.
- Cada mensagem: tamanho em `u32` little-endian, seguido do corpo serializado com [`postcard`](https://docs.rs/postcard).
- `VERSION = 1`. O `postcard` numera as variantes dos enums na ordem de declaração, então **variantes novas entram sempre no final**, para os clientes antigos continuarem funcionando.

## Mensagens do cliente (`ToRoom`)
| Variante | Para quê |
|---|---|
| `Hello` | entrada antiga (uma sala só): cai na sala padrão |
| `Playing(String)` | informa o que o jogador está jogando |
| `Packet { to, body }` | pacote do jogo para um MAC ou broadcast |
| `ListRooms { version }` | pede a lista de salas abertas |
| `JoinRoom { version, nickname, room, password, create, most }` | entra numa sala, ou cria (`create`) com no máximo `most` jogadores |

## Mensagens do servidor (`FromRoom`)
`Welcome { mac, name }`, `Refused(String)`, `Members(Vec<Member>)`, `Packet { from, body }`, `Rooms(Vec<RoomInfo>)`.

## Regras das salas
- Sala padrão ("Sala Medarot") é **permanente**; as criadas pelos jogadores somem quando o último sai.
- No máximo 16 salas; nome de 1 a 24 caracteres; 2 a 4 jogadores por sala; senha opcional, por sala.
- Cliente antigo (`Hello`) continua entrando na sala padrão.
- O servidor trava na ordem `hub → sala` ao mexer em várias salas (sem deadlock).

## Testar
`cargo test` na pasta `rede/` roda os testes (lista, criação e desaparecimento de sala, senha, recusas, isolamento entre salas, cliente antigo, limites de jogadores). `lista_salas host:porta` mostra as salas de um servidor no ar.
