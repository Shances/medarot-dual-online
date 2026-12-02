# AGENTS.md — regras para quem mexer neste código (pessoa ou IA)

1. **Nunca** adicione o jogo, dumps (`.3ds`, `.cci`, `.cia`), código C gerado, bibliotecas (`.so`, `.dll`) nem saves. O `.gitignore` bloqueia; não force.
2. Não escreva endereços de servidor, caminhos pessoais, nomes de terceiros ou segredos no código ou nas prints. O servidor fica em `servidor.txt` (fora do Git).
3. O código do jogo não é reescrito: é recompilado (`3dsrecomp`) e executado pelo host. Não invente lógica do jogo a partir de suposições; valores esperados vêm do jogo original rodando num oráculo.
4. Não edite código gerado à mão; ajustes são patches por script que conferem os bytes antes.
5. Scripts e migrações devem ser idempotentes (rodar 1 ou 100 vezes dá o mesmo resultado).
6. Mudanças de rede: variantes novas dos enums do protocolo entram **no final** (compatibilidade com clientes antigos).
7. Antes de enviar: `cargo test` em `host/`, `launcher/` e `rede/`. Código gerado só por IA precisa de revisão humana.
8. Código novo é MIT (ver `LICENSE`); dependências mantêm suas licenças.
