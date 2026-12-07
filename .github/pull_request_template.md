<!--
Obrigado por contribuir com o Local Photo.

Baseie o PR em `main`, a única branch de integração. Apague as seções que não se aplicam.
-->

## O que muda

<!-- Qual comportamento é diferente depois, e por quê. Se fecha uma issue, escreva `Fixes #123`. -->

## Como você verificou

<!-- Os comandos que rodou e o que disseram. Por crate é suficiente e preferível:
     `cargo test -p <crate>`. O CI roda o workspace inteiro em todo PR. -->

- [ ] `cargo fmt --check`
- [ ] clippy com `-D warnings` nos crates que mudei
- [ ] testes passam nos crates que mudei
- [ ] `cargo xtask layers` (se mexi em fronteira de crate) e `cargo xtask assets` (se adicionei asset)

**Testes.** Comportamento novo precisa de teste na escala certa — unitário, de integração do crate
ou ponta a ponta. Para correção de bug, **confirme que o teste falha antes da correção**.

## Never-crash

Todo arquivo, comando, chamada MCP, arquivo de preferências e tecla é entrada não confiável
(`AGENTS.md`).

- [ ] Nenhum `unwrap`/`expect`/`panic!`/`unreachable!`/`todo!` novo fora de testes
- [ ] Nenhuma indexação ou slice com posição vinda da entrada (`get`, e strings só em fronteira de
      caractere); aritmética checada ou saturante; alocação dimensionada pela entrada é limitada;
      recursão tem limite
- [ ] Nenhum `unsafe` novo
- [ ] Todo crash corrigido tem um teste sintético de regressão

## Proveniência

- [ ] Nenhum asset copiado de produto proprietário (Photoshop e afins); só specs públicas e observação
- [ ] Nenhum arquivo de fonte novo fora do espelho `assets/craft-fonts` (a fonte é o repo
      [Styx-Studios/local-libs](https://github.com/Styx-Studios/local-libs))
- [ ] Todo asset novo tem linha em `ATTRIBUTION.md`
- [ ] Nenhuma dependência `git+` (o CI valida)

## Documentação

- [ ] Docs atualizados se o comportamento documentado mudou (`docs/`, README do crate)

## O que o revisor deve olhar primeiro

<!-- A decisão que você tem menos certeza, uma restrição deliberada que quer fixada, ou uma
     mudança de comportamento que quem já usa vai notar. -->
