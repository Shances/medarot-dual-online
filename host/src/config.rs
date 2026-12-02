//! linha de comando, sem dependências; todo caminho de dado vem daqui, nada fixo no código

use std::path::PathBuf;

pub const USAGE: &str = "\
uso: medarot-host --so <jogo.so> --code <code_decompressed.bin> --romfs <pasta-ou-imagem> [opções]

obrigatórios:
  --so <arquivo>          a biblioteca que o 3dsrecomp gerou (ABI 8)
  --code <arquivo>        o código descomprimido (text+rodata+data contíguos)
  --romfs <caminho>       pasta extraída do RomFS, ou imagem (nível 3 ou IVFC)

opções:
  --save <pasta>          onde fica o save (padrão ./save-medarot)
  --quadros <n>           para depois de n VBlanks (padrão 600)
  --rapido                quando todas as threads esperam, pula o relógio em vez de dormir
  --oraculo <log>         compara a sequência IPC com o log do Zakuro (ref/oraculo/ipc_primeiros_3000.log)
  --ipc-log <arquivo>     grava cada pedido IPC no formato do oráculo
  --log <arquivo>         grava o log inteiro (o stderr fica com INFO para cima)
  -v / -vv                DEBUG / TRACE
  --stub-sucesso          comando IPC desconhecido responde sucesso e zeros (como o Zakuro) em vez de 'não implementado'
  --sem-dsp-irq           desliga o sinal extra de interrupção do DSP a cada VBlank (padrão: desligado; áudio já sinaliza por quadro)
  --wav <arquivo>         grava o som num WAV 32728 Hz estéreo 16 bits, sem tocar
  --volume <0-1>          volume do som (padrão 0.4)
  --som                   toca o som na saída de áudio padrão (use sem --rapido)
  --vulkan                desenha a 3D na GPU do computador (Vulkan) em vez do rasterizador por software
  --resolucao <1-4>       resolução interna da GPU Vulkan (1 a 4, padrão 1)
  --janela                abre a janela ao vivo (teclado e mouse); use sem --rapido para tempo real
  --janela-gpu            abre a janela direta pela GPU (winit + Vulkan swapchain)
  --sem-widescreen        desliga o widescreen mesmo se o config.toml pedir
  --widescreen[=16:9]    EXPERIMENTO W: 3D da tela de cima em 16:9 (campo de visão maior), 2D ancorado; desligado por padrão
  --interpolar            apresenta a 60 FPS gerando 2 intermediários na GPU por ciclo de 20 Hz (pacing gap 3)
  --filtro <nenhum|suave|nitido|fxaa|supersampling> filtro da GPU (alias: area)
  --nitidez <0-1>         nitidez após supersampling (padrão: 0.2)
  --ajustar               abre janela máxima no monitor com escala fracionária
  --layout <empilhado|lado-a-lado|topo-grande|unica> disposição das telas (padrão: empilhado)
  --top-width <largura>   largura da tela superior em pixels lógicos para razão de aspecto configurável
  --dump-apresentado <pasta> grava as telas apresentadas em PNG
  --stat-smooth <arquivo> grava estatísticas de smooth por quadro do jogo
  --stat-tempo <arquivo>  grava ritmo de apresentação e tempos de quadro em CSV
  --stat-draws <arquivo>  grava classificação e assinaturas de draws em CSV
  --escala <1-3>          escala da janela (padrão 2)
  --trace-gpu <quadro>    com RUST_LOG=zakuro_gpu=trace, liga o log da GPU só entre o quadro e +30 (diagnóstico)
  --gravar <arquivo>      grava a sua entrada (janela ao vivo) num replay reproduzível com --replay
  --replay <arquivo>      entrada por quadro, no formato do replay do Zakuro (gerado por fase1/entrada/roteiro.py)
  --capturas <pasta>      grava as duas telas em PNG nos quadros de --capturar
  --capturar <q1,q2,...>  quadros das capturas (precisa de --capturas)
  --dsp-irq               sinaliza a cada VBlank os eventos de interrupção que o jogo registrou no dsp::DSP
  --base <hex>            onde o código é carregado (padrão 0x00100000)
  --entrada <hex>         ponto de entrada (padrão = base)
  --bss <hex>             tamanho do bss logo depois do código (padrão 0x979D0)
  --pilha <hex>           tamanho da pilha da thread principal (padrão 0x40000)
  --prioridade <hex>      prioridade da thread principal (padrão 0x30)
  --app-mem <hex>         bytes da região APPLICATION (padrão 0x4000000, 64 MiB)
  --linear <hex>          base virtual do heap linear (padrão 0x14000000, o do 3DS antigo; 0x30000000 é o do New 3DS)
  --program-id <hex>      id do título (padrão 0x000400000009F000)
  --regiao <n>            região do cfg:u (padrão 0, Japão)
  --idioma <n>            idioma do cfg:u (padrão 0, japonês)
  --fatia <n>             instruções por fatia de execução (padrão 200000)
  --sala <end:porta>      conecta a uma sala de rede para sem fio local (UDS)
  --apelido <nome>        apelido na sala de rede (padrão 'host')
  --sala-nome <nome>      entra na sala com esse nome do servidor (sem ela, na sala padrão); com --sala-criar, cria a sala
  --sala-senha <senha>    senha da sala (ao entrar ou ao criar)
  --sala-criar            cria a sala --sala-nome em vez de entrar numa existente
  --sala-max <2-4>        limite de jogadores da sala criada (padrão 4)
  --config <arquivo>      lê valores padrão deste config.toml (se existir) e salva opções nele
  --tela-cheia            abre a janela GPU em tela cheia sem bordas
  --sem-tela-cheia        força modo janela mesmo se tela_cheia=true no config.toml
  --sem-interpolar        desliga a interpolação 60 FPS mesmo se interpolar=true no config.toml
  --abrir-menu-no-quadro <n> abre o menu de opções automaticamente a partir do quadro n
  --menu-item <k>         seleciona o item k (0 a 9) ao abrir o menu automaticamente";

/// Sala de rede padrão do multijogador (VPS do dono).
/// Servidor usado quando nada foi configurado e não há `servidor.txt`.
pub const SALA_PADRAO: &str = "127.0.0.1:24873";

/// Servidor padrão: a primeira linha de `servidor.txt` (ao lado do executável ou na pasta atual); senão `SALA_PADRAO`.
/// O endereço do servidor de cada grupo fica nesse arquivo (que não vai para o Git), e não no código.
pub fn servidor_padrao() -> String {
    let mut candidatos: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidatos.push(dir.join("servidor.txt"));
        }
    }
    candidatos.push("servidor.txt".into());
    candidatos
        .into_iter()
        .find_map(|c| std::fs::read_to_string(c).ok())
        .and_then(|t| t.lines().next().map(|l| l.trim().to_owned()))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| SALA_PADRAO.to_owned())
}

/// Troca o botão Story do título pelo descritor de `Seq_InWireless` (abre o 通信対戦 direto); escrita no quadro 2000.
pub const POKE_ONLINE: &str = "2000:0x454940:fc4d3c00c04d3c00e04d3c00d04d3c002c4c3c00010000000000000000000000";

impl Config {
    /// Conecta ao servidor de sala conforme as flags: sala nomeada (entrar/criar, com senha) ou a sala padrão.
    pub fn conectar_sala(&self, endereco: &str) -> Result<crate::room::Connection, String> {
        match &self.sala_nome {
            Some(nome) => crate::room::Connection::join_room(
                endereco,
                &self.apelido,
                nome,
                &self.sala_senha,
                self.sala_criar,
                self.sala_max,
            ),
            None => crate::room::Connection::join(endereco, &self.apelido, &self.sala_senha),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub library: PathBuf,
    pub code: PathBuf,
    pub romfs: PathBuf,
    pub save: PathBuf,
    pub frames: u64,
    pub fast: bool,
    pub oracle: Option<PathBuf>,
    pub ipc_log: Option<PathBuf>,
    pub log: Option<PathBuf>,
    pub verbosity: u8,
    pub stub_success: bool,
    pub dsp_irq: bool,
    pub sala: Option<String>,
    /// nome da sala (no servidor com várias salas); sem ele entra na sala padrão, como os clientes antigos
    pub sala_nome: Option<String>,
    pub sala_senha: String,
    /// cria a sala `sala_nome` em vez de entrar numa existente
    pub sala_criar: bool,
    /// limite de jogadores ao criar (2 a 4)
    pub sala_max: u8,
    pub apelido: String,
    /// apelido explícito vindo do config.toml ou de --apelido (None se nenhum dos dois definiu)
    pub apelido_config: Option<String>,
    /// dithering da tela de cima: 0 desligado, 1 leve, 2 médio, 3 forte (config.toml `dithering`)
    pub dithering: u8,
    /// tecla do teclado que mostra/esconde o painel da tela de baixo (config.toml `atalho_painel_tecla`)
    pub atalho_painel_tecla: String,
    /// botão do controle que mostra/esconde o painel (config.toml `atalho_painel_botao`); não chega ao jogo
    pub atalho_painel_botao: String,
    /// caminho do config.toml para leitura de padrões e persistência pelo menu
    pub config_path: Option<PathBuf>,
    /// iniciar a janela GPU em tela cheia
    pub fullscreen: bool,
    /// quadro (1-indexado nas capturas) em que o menu abre automaticamente para testes/provas
    pub abrir_menu_no_quadro: Option<u64>,
    /// item selecionado ao abrir o menu automaticamente (0 a 9)
    pub menu_item: Option<usize>,
    /// escritas na memória do jogo em um quadro: (quadro, endereço, bytes); diagnóstico e experimentos (--poke)
    pub pokes: Vec<(u64, u32, Vec<u8>)>,
    /// pasta e quadros das capturas das duas telas (PNG)
    pub capture_dir: Option<PathBuf>,
    pub replay: Option<PathBuf>,
    /// grava a entrada do jogador num replay (formato do Zakuro), para reproduzir travamentos
    pub record: Option<PathBuf>,
    /// liga o trace detalhado da GPU só de q a q+30 (use com RUST_LOG=zakuro_gpu=trace)
    pub trace_gpu_from: Option<u64>,
    /// janela ao vivo e a escala dela (1 ou 2)
    pub window: bool,
    pub window_gpu: bool,
    pub interpolate: bool,
    /// experimento W: proporção da tela de cima (ex.: 16/9); none = 5:3 original
    pub widescreen: Option<f32>,
    pub filter: zakuro_gpu::ScreenFilter,
    pub sharpness: f32,
    pub adjust: bool,
    pub layout: zakuro_gpu::ScreenLayout,
    pub top_width: f32,
    pub shared_device: Option<std::sync::Arc<zakuro_gpu::SharedDevice>>,
    pub dump_apresentado: Option<PathBuf>,
    pub dump_n: Option<usize>,
    pub dump_desde: Option<u64>,
    pub stat_smooth: Option<PathBuf>,
    pub stat_tempo: Option<PathBuf>,
    pub stat_draws: Option<PathBuf>,
    /// desenha na GPU do computador (Vulkan)
    pub vulkan: bool,
    /// resolução interna da GPU Vulkan (1 a 4)
    pub resolution: u32,
    /// toca o som na saída padrão
    pub audio: bool,
    /// volume de 0.0 a 1.0
    pub volume: f32,
    /// grava o som misturado num WAV (para conferir sem tocar)
    pub wav: Option<PathBuf>,
    pub scale: usize,
    pub capture_frames: Vec<u64>,
    pub base: u32,
    pub entry: Option<u32>,
    pub bss: u32,
    pub stack: u32,
    pub priority: u32,
    pub app_mem: u32,
    pub linear_base: u32,
    pub program_id: u64,
    pub region: u8,
    pub language: u8,
    pub slice: i32,
}

impl Config {
    /// a configuração dos testes, sem arquivos
    pub fn for_tests() -> Config {
        Config {
            library: PathBuf::new(),
            code: PathBuf::new(),
            romfs: PathBuf::new(),
            save: std::env::temp_dir().join(format!("medarot-host-save-{}", std::process::id())),
            frames: 1,
            fast: true,
            oracle: None,
            ipc_log: None,
            log: None,
            verbosity: 0,
            stub_success: false,
            dsp_irq: false,
            sala: None,
            sala_nome: None,
            sala_senha: String::new(),
            sala_criar: false,
            sala_max: 4,
            apelido: "host".to_owned(),
            apelido_config: None,
            dithering: 2,
            atalho_painel_tecla: "Tab".to_owned(),
            atalho_painel_botao: "Start".to_owned(),
            config_path: None,
            fullscreen: false,
            abrir_menu_no_quadro: None,
            menu_item: None,
            pokes: Vec::new(),
            capture_dir: None,
            replay: None,
            record: None,
            trace_gpu_from: None,
            window: false,
            window_gpu: false,
            interpolate: false,
            widescreen: None,
            filter: zakuro_gpu::ScreenFilter::Smooth,
            sharpness: 0.2,
            adjust: false,
            layout: zakuro_gpu::ScreenLayout::Stacked,
            top_width: zakuro_gpu::backend::TOP_WIDTH,
            shared_device: None,
            dump_apresentado: None,
            dump_n: None,
            dump_desde: None,
            stat_smooth: None,
            stat_tempo: None,
            stat_draws: None,
            vulkan: false,
            resolution: 1,
            audio: false,
            volume: 0.4,
            wav: None,
            scale: 2,
            capture_frames: Vec::new(),
            base: 0x0010_0000,
            entry: None,
            bss: 0x979D0,
            stack: 0x4_0000,
            priority: 0x30,
            app_mem: 0x0400_0000,
            linear_base: 0x1400_0000,
            program_id: 0x0004_0000_0009_F000,
            region: 0,
            language: 0,
            slice: 200_000,
        }
    }

    pub fn entry(&self) -> u32 {
        self.entry.unwrap_or(self.base)
    }

    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Config, String> {
        #[cfg(not(test))]
        let padrao = crate::config_jogo::caminho_config_padrao().ok();
        #[cfg(test)]
        let padrao: Option<PathBuf> = None;
        Self::parse_com_padrao(args, padrao.as_deref())
    }

    /// Analisa argumentos aplicando precedência: flags explícitas > config.toml (se existir) > padrão interno.
    pub fn parse_com_padrao(
        args: impl IntoIterator<Item = String>,
        config_padrao: Option<&std::path::Path>,
    ) -> Result<Config, String> {
        let mut config = Config::for_tests();
        config.save = PathBuf::from("save-medarot");
        config.frames = 600;
        config.fast = false;
        let mut library = None;
        let mut code = None;
        let mut romfs = None;
        let mut caminho_config_cli: Option<PathBuf> = None;
        let mut viu_resolucao = false;
        let mut viu_filtro = false;
        let mut viu_nitidez = false;
        let mut viu_layout = false;
        let mut viu_volume = false;
        let mut viu_interpolar = false;
        let mut viu_tela_cheia = false;
        let mut viu_widescreen = false;
        let mut viu_sala = false;
        let mut viu_apelido = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} precisa de um valor"));
            match arg.as_str() {
                "--so" => library = Some(PathBuf::from(value("--so")?)),
                "--code" => code = Some(PathBuf::from(value("--code")?)),
                "--romfs" => romfs = Some(PathBuf::from(value("--romfs")?)),
                "--save" => config.save = PathBuf::from(value("--save")?),
                "--quadros" => config.frames = number(&value("--quadros")?)?,
                "--rapido" => config.fast = true,
                "--oraculo" => config.oracle = Some(PathBuf::from(value("--oraculo")?)),
                "--ipc-log" => config.ipc_log = Some(PathBuf::from(value("--ipc-log")?)),
                "--log" => config.log = Some(PathBuf::from(value("--log")?)),
                "-v" => config.verbosity = config.verbosity.max(1),
                "-vv" => config.verbosity = 2,
                "--stub-sucesso" => config.stub_success = true,
                "--wav" => config.wav = Some(PathBuf::from(value("--wav")?)),
                "--volume" => {
                    viu_volume = true;
                    config.volume = value("--volume")?.replace(',', ".").parse::<f32>().map_err(|_| "--volume espera um número de 0 a 1".to_owned())?.clamp(0.0, 1.0);
                }
                "--som" => config.audio = true,
                "--vulkan" => config.vulkan = true,
                "--resolucao" => {
                    viu_resolucao = true;
                    config.vulkan = true;
                    config.resolution = (number(&value("--resolucao")?)? as u32).clamp(1, 4);
                }
                "--janela" => config.window = true,
                "--janela-gpu" => {
                    config.window_gpu = true;
                    config.vulkan = true;
                }
                "--interpolar" => {
                    viu_interpolar = true;
                    config.interpolate = true;
                    config.vulkan = true;
                }
                "--sem-interpolar" => {
                    viu_interpolar = true;
                    config.interpolate = false;
                }
                "--tela-cheia" => {
                    viu_tela_cheia = true;
                    config.fullscreen = true;
                }
                "--sem-widescreen" => {
                    viu_widescreen = true;
                    config.widescreen = None;
                }
                "--sem-tela-cheia" => {
                    viu_tela_cheia = true;
                    config.fullscreen = false;
                }
                "--config" => {
                    caminho_config_cli = Some(PathBuf::from(value("--config")?));
                }
                "--abrir-menu-no-quadro" => {
                    config.abrir_menu_no_quadro = Some(number(&value("--abrir-menu-no-quadro")?)?);
                }
                "--menu-item" => {
                    config.menu_item = Some(number(&value("--menu-item")?)? as usize);
                }
                "--filtro" => {
                    viu_filtro = true;
                    let f = value("--filtro")?;
                    config.filter = crate::config_jogo::parse_filtro(&f)?;
                }
                "--nitidez" => {
                    viu_nitidez = true;
                    config.sharpness = value("--nitidez")?.replace(',', ".").parse::<f32>().map_err(|_| "--nitidez espera número entre 0 e 1".to_owned())?.clamp(0.0, 1.0);
                }
                "--ajustar" => config.adjust = true,
                "--layout" => {
                    viu_layout = true;
                    let l = value("--layout")?;
                    config.layout = crate::config_jogo::parse_layout(&l)?;
                }
                "--top-width" => {
                    config.top_width = value("--top-width")?.replace(',', ".").parse::<f32>().map_err(|_| "--top-width espera um número decimal".to_owned())?.clamp(100.0, 1920.0);
                }
                "--dump-apresentado" => config.dump_apresentado = Some(PathBuf::from(value("--dump-apresentado")?)),
                "--dump-n" | "--n" => config.dump_n = Some(number(&value("--dump-n / --n")?)? as usize),
                "--dump-desde" => config.dump_desde = Some(number(&value("--dump-desde")?)?),
                "--stat-smooth" => config.stat_smooth = Some(PathBuf::from(value("--stat-smooth")?)),
                "--stat-tempo" => config.stat_tempo = Some(PathBuf::from(value("--stat-tempo")?)),
                "--stat-draws" => config.stat_draws = Some(PathBuf::from(value("--stat-draws")?)),
                "--escala" => config.scale = (number(&value("--escala")?)? as usize).clamp(1, 3),
                "--trace-gpu" => config.trace_gpu_from = Some(number(&value("--trace-gpu")?)?),
                "--gravar" => config.record = Some(PathBuf::from(value("--gravar")?)),
                "--poke" => {
                    // QUADRO:ENDEREÇO:HEX (ex.: 2000:0x454940:fc4d3c00...), os bytes em hexadecimal corrido
                    let text = value("--poke")?;
                    let partes: Vec<&str> = text.splitn(3, ':').collect();
                    if partes.len() != 3 || partes[2].len() % 2 != 0 {
                        return Err(format!("--poke espera QUADRO:ENDEREÇO:HEX, recebeu {text}"));
                    }
                    let bytes: Result<Vec<u8>, _> = (0..partes[2].len() / 2).map(|i| u8::from_str_radix(&partes[2][i * 2..i * 2 + 2], 16)).collect();
                    config.pokes.push((number(partes[0])?, number32(partes[1])?, bytes.map_err(|e| format!("hex inválido em --poke: {e}"))?));
                }
                "--replay" => config.replay = Some(PathBuf::from(value("--replay")?)),
                "--capturas" => config.capture_dir = Some(PathBuf::from(value("--capturas")?)),
                w if w == "--widescreen" || w.starts_with("--widescreen=") => {
                    viu_widescreen = true;
                    let ratio = w.strip_prefix("--widescreen=").unwrap_or("16:9");
                    let (a, b) = ratio.split_once(':').ok_or_else(|| format!("--widescreen=L:A, recebi {ratio}"))?;
                    let (a, b): (f32, f32) = (a.trim().parse().map_err(|_| "--widescreen: largura".to_owned())?, b.trim().parse().map_err(|_| "--widescreen: altura".to_owned())?);
                    if !(a > 0.0 && b > 0.0 && a / b > 5.0 / 3.0) {
                        return Err("--widescreen precisa de proporção maior que 5:3".to_owned());
                    }
                    config.widescreen = Some(a / b);
                }
                "--capturar" => config.capture_frames = value("--capturar")?.split(',').filter_map(|f| f.trim().parse().ok()).collect(),
                "--dsp-irq" => config.dsp_irq = true,
                "--sem-dsp-irq" => config.dsp_irq = false,
                "--base" => config.base = number32(&value("--base")?)?,
                "--entrada" => config.entry = Some(number32(&value("--entrada")?)?),
                "--bss" => config.bss = number32(&value("--bss")?)?,
                "--pilha" => config.stack = number32(&value("--pilha")?)?,
                "--prioridade" => config.priority = number32(&value("--prioridade")?)?,
                "--app-mem" => config.app_mem = number32(&value("--app-mem")?)?,
                "--linear" => config.linear_base = number32(&value("--linear")?)?,
                "--program-id" => config.program_id = number(&value("--program-id")?)?,
                "--regiao" => config.region = number(&value("--regiao")?)? as u8,
                "--idioma" => config.language = number(&value("--idioma")?)? as u8,
                "--fatia" => config.slice = number(&value("--fatia")?)?.clamp(10_000, i32::MAX as u64) as i32,
                "--sala" => {
                    viu_sala = true;
                    let s = value("--sala")?;
                    config.sala = (!s.trim().is_empty()).then_some(s);
                }
                "--sala-nome" => {
                    let n = value("--sala-nome")?;
                    config.sala_nome = (!n.trim().is_empty()).then(|| n.trim().to_owned());
                }
                "--sala-senha" => config.sala_senha = value("--sala-senha")?,
                "--sala-criar" => config.sala_criar = true,
                "--sala-max" => config.sala_max = number(&value("--sala-max")?)?.clamp(2, 4) as u8,
                "--apelido" => {
                    viu_apelido = true;
                    let a = value("--apelido")?;
                    config.apelido_config = (!a.trim().is_empty()).then(|| a.trim().to_owned());
                    config.apelido = a;
                }
                "-h" | "--help" | "--ajuda" => return Err(USAGE.to_owned()),
                other => return Err(format!("opção desconhecida: {other}\n\n{USAGE}")),
            }
        }
        // Precedência: flags explícitas na linha de comando > config.toml (quando existe) > padrão interno.
        let caminho_cfg = caminho_config_cli.or_else(|| config_padrao.map(PathBuf::from));
        if let Some(ref arq) = caminho_cfg {
            if let Some(cfg_arq) = crate::config_jogo::carregar_config_se_existir(arq)? {
                if !viu_resolucao {
                    config.resolution = cfg_arq.resolucao;
                }
                if !viu_filtro {
                    config.filter = crate::config_jogo::parse_filtro(&cfg_arq.filtro)
                        .unwrap_or(zakuro_gpu::ScreenFilter::Supersampling);
                }
                if !viu_nitidez {
                    config.sharpness = cfg_arq.nitidez;
                }
                if !viu_layout {
                    config.layout = crate::config_jogo::parse_layout(&cfg_arq.layout)
                        .unwrap_or(zakuro_gpu::ScreenLayout::Stacked);
                }
                if !viu_volume {
                    config.volume = cfg_arq.volume;
                }
                if !viu_interpolar {
                    config.interpolate = cfg_arq.interpolar;
                }
                if !viu_tela_cheia {
                    config.fullscreen = cfg_arq.tela_cheia;
                }
                config.dithering = crate::config_jogo::dither_nivel(&cfg_arq.dithering);
                if !viu_widescreen {
                    config.widescreen = crate::config_jogo::widescreen_aspecto(crate::config_jogo::widescreen_nivel(&cfg_arq.widescreen));
                }
                config.atalho_painel_tecla = cfg_arq.atalho_painel_tecla.clone();
                config.atalho_painel_botao = cfg_arq.atalho_painel_botao.clone();
                if !viu_sala {
                    config.sala = cfg_arq.sala;
                }
                if !viu_apelido {
                    config.apelido_config = cfg_arq.apelido.clone();
                    if let Some(apelido) = cfg_arq.apelido {
                        config.apelido = apelido;
                    }
                }
            }
        }
        config.config_path = caminho_cfg;
        // experimento W: a janela GPU apresenta a tela de cima na largura do widescreen (o desenho já vem comprimido)
        if let Some(aspect) = config.widescreen {
            if config.top_width == zakuro_gpu::backend::TOP_WIDTH {
                config.top_width = 240.0 * aspect;
            }
        }
        if config.stat_tempo.is_none() {
            if let Ok(path) = std::env::var("MEDAROT_STAT_TEMPO") {
                if !path.trim().is_empty() {
                    config.stat_tempo = Some(PathBuf::from(path.trim()));
                }
            }
        }
        if config.stat_draws.is_none() {
            if let Ok(path) = std::env::var("MEDAROT_STAT_DRAWS") {
                if !path.trim().is_empty() {
                    config.stat_draws = Some(PathBuf::from(path.trim()));
                }
            }
        }
        config.library = library.ok_or_else(|| format!("falta --so\n\n{USAGE}"))?;
        config.code = code.ok_or_else(|| format!("falta --code\n\n{USAGE}"))?;
        config.romfs = romfs.ok_or_else(|| format!("falta --romfs\n\n{USAGE}"))?;
        Ok(config)
    }
}

/// decimal, ou hex com 0x
pub fn number(text: &str) -> Result<u64, String> {
    let clean = text.replace('_', "");
    let parsed = match clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => clean.parse(),
    };
    parsed.map_err(|_| format!("número inválido: {text}"))
}

fn number32(text: &str) -> Result<u32, String> {
    let value = number(text)?;
    u32::try_from(value).map_err(|_| format!("não cabe em 32 bits: {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn caminhos_vem_da_linha_de_comando() {
        let config = Config::parse(args(&["--so", "/a/jogo.so", "--code", "/b/code.bin", "--romfs", "/c/romfs", "--quadros", "30", "--pilha", "0x8000"])).unwrap();
        assert_eq!(config.library, PathBuf::from("/a/jogo.so"));
        assert_eq!(config.code, PathBuf::from("/b/code.bin"));
        assert_eq!(config.romfs, PathBuf::from("/c/romfs"));
        assert_eq!(config.frames, 30);
        assert_eq!(config.stack, 0x8000);
        assert_eq!(config.entry(), 0x0010_0000);
        assert_eq!(config.resolution, 1);
        let res_cfg = Config::parse(args(&["--so", "a", "--code", "b", "--romfs", "c", "--resolucao", "3"])).unwrap();
        assert_eq!(res_cfg.resolution, 3);
        assert!(res_cfg.vulkan);
        let filt_cfg = Config::parse(args(&["--so", "a", "--code", "b", "--romfs", "c", "--filtro", "nitido", "--layout", "unica"])).unwrap();
        assert_eq!(filt_cfg.filter, zakuro_gpu::ScreenFilter::Sharp);
        let area_cfg = Config::parse(args(&["--so", "a", "--code", "b", "--romfs", "c", "--filtro", "area", "--nitidez", "0.3", "--ajustar"])).unwrap();
        assert_eq!(area_cfg.filter, zakuro_gpu::ScreenFilter::Supersampling);
        assert_eq!(area_cfg.sharpness, 0.3);
        assert!(area_cfg.adjust);
        assert_eq!(filt_cfg.layout, zakuro_gpu::ScreenLayout::Single);
        assert!(!config.dsp_irq);
        let unido = Config::parse(args(&[
            "--so", "a", "--code", "b", "--romfs", "c",
            "--janela-gpu", "--interpolar", "--escala", "3",
            "--sala", "127.0.0.1:24873", "--apelido", "convidado", "--dsp-irq",
        ])).unwrap();
        assert!(unido.window_gpu && unido.interpolate && unido.vulkan);
        assert_eq!(unido.scale, 3);
        assert_eq!(unido.sala.as_deref(), Some("127.0.0.1:24873"));
        assert_eq!(unido.apelido, "convidado");
        assert!(unido.dsp_irq);
        let sem_irq = Config::parse(args(&["--so", "a", "--code", "b", "--romfs", "c", "--dsp-irq", "--sem-dsp-irq"])).unwrap();
        assert!(!sem_irq.dsp_irq);
        assert!(Config::parse(args(&["--so", "x"])).is_err());
        assert!(Config::parse(args(&["--nada"])).is_err());
    }

    #[test]
    fn widescreen_desligado_por_padrao() {
        let base = ["--so", "a", "--code", "b", "--romfs", "c"];
        let off = Config::parse(args(&base)).unwrap();
        assert_eq!(off.widescreen, None);
        assert_eq!(off.top_width, zakuro_gpu::backend::TOP_WIDTH);
        let on = Config::parse(args(&[&base[..], &["--widescreen"]].concat())).unwrap();
        assert!((on.widescreen.unwrap() - 16.0 / 9.0).abs() < 1e-6);
        assert!((on.top_width - 240.0 * 16.0 / 9.0).abs() < 1e-3);
        assert!(Config::parse(args(&[&base[..], &["--widescreen=4:3"]].concat())).is_err());
    }

    #[test]
    fn numeros() {
        assert_eq!(number("0x979D0").unwrap(), 0x979D0);
        assert_eq!(number("600").unwrap(), 600);
        assert_eq!(number("0x0004_0000_0009_F000").unwrap(), 0x0004_0000_0009_F000);
        assert!(number("zz").is_err());
    }
}
