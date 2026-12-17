//! Custo do SQLCipher (M1-12): o mesmo trabalho com e sem criptografia.
//!
//! Monta um banco com 50 mil e-mails falsos e mede abrir, inserir, buscar por
//! remetente e por assunto no FTS5 e paginar a lista, além do tamanho do
//! arquivo. Todos os dados são inventados aqui mesmo.
//!
//! Rodar: `cargo bench -p triador-store --bench sqlcipher`. A tabela sai na
//! tela e, no GitHub Actions, também no resumo do job.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use triador_store::{DatabaseKey, open};

const EMAILS: usize = 50_000;
const SEARCHES: usize = 200;
const PAGE: i64 = 50;
/// Os tamanhos de cache de páginas medidos, em KiB. O padrão do SQLite é
/// 2 MiB; com o SQLCipher, cada página que sai do cache tem de ser decifrada
/// de novo na próxima leitura, então o cache pesa mais que no banco aberto.
const CACHES_KIB: [u32; 2] = [2_000, 8_000];

const FIRST_NAMES: [&str; 12] = [
    "ana", "bruno", "carla", "diego", "elisa", "fabio", "gabi", "heitor", "iara", "joao", "karen",
    "lucas",
];
const LAST_NAMES: [&str; 8] = [
    "souza", "lima", "rocha", "alves", "costa", "melo", "dias", "pires",
];
const DOMAINS: [&str; 6] = [
    "exemplo.com.br",
    "loja-teste.com.br",
    "banco-ficticio.com.br",
    "escola-modelo.org",
    "noticias-falsas.net",
    "servico-demo.com",
];
const SUBJECT_WORDS: [&str; 24] = [
    "fatura",
    "pedido",
    "entrega",
    "promoção",
    "reunião",
    "relatório",
    "boleto",
    "senha",
    "convite",
    "newsletter",
    "cadastro",
    "desconto",
    "aviso",
    "contrato",
    "proposta",
    "agenda",
    "resumo",
    "pagamento",
    "confirmação",
    "orçamento",
    "evento",
    "atualização",
    "cupom",
    "lembrete",
];

#[derive(Clone, Copy)]
enum Case {
    Plain,
    Encrypted,
}

impl Case {
    fn label(self) -> &'static str {
        match self {
            Self::Plain => "Sem criptografia",
            Self::Encrypted => "Com SQLCipher",
        }
    }

    fn key(self) -> Option<DatabaseKey> {
        match self {
            Self::Plain => None,
            // Uma chave fixa e inventada, só para a medida.
            Self::Encrypted => Some(DatabaseKey::from_bytes([0x5a; 32])),
        }
    }
}

struct Measure {
    case: Case,
    cache_kib: u32,
    insert: Duration,
    open: Duration,
    by_sender: Duration,
    by_subject: Duration,
    page: Duration,
    pages: usize,
    bytes: u64,
}

/// Um gerador simples e fixo, para que os dois casos usem os mesmos dados.
struct Fake(u64);

impl Fake {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.next() % list.len()]
    }
}

fn main() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let mut table = String::new();
    for cache_kib in CACHES_KIB {
        let measures: Vec<Measure> = [Case::Plain, Case::Encrypted]
            .into_iter()
            .map(|case| {
                let path = dir
                    .path()
                    .join(format!("{}-{cache_kib}.db", case.label().len()));
                measure(case, cache_kib, &path)
            })
            .collect();
        table.push_str(&render(&measures));
    }

    print!("{table}");
    if let Ok(summary) = std::env::var("GITHUB_STEP_SUMMARY") {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(summary)
            .expect("the job summary");
        file.write_all(table.as_bytes()).expect("the job summary");
    }
}

fn with_cache(connection: &Connection, cache_kib: u32) {
    connection
        .execute_batch(&format!("PRAGMA cache_size = -{cache_kib};"))
        .expect("cache size");
}

fn measure(case: Case, cache_kib: u32, path: &Path) -> Measure {
    let key = case.key();

    let started = Instant::now();
    {
        let mut connection = open(path, key.as_ref()).expect("open");
        with_cache(&connection, cache_kib);
        fill(&mut connection);
    }
    let insert = started.elapsed();

    let started = Instant::now();
    let connection = open(path, key.as_ref()).expect("open again");
    let open = started.elapsed();
    with_cache(&connection, cache_kib);

    let by_sender = searches(&connection, "sender", &LAST_NAMES);
    let by_subject = searches(&connection, "subject", &SUBJECT_WORDS);
    let (page, pages) = paginate(&connection);
    drop(connection);

    let bytes = fs::metadata(path).expect("the database file").len();
    Measure {
        case,
        cache_kib,
        insert,
        open,
        by_sender,
        by_subject,
        page,
        pages,
        bytes,
    }
}

fn fill(connection: &mut Connection) {
    connection
        .execute_batch(
            "CREATE TABLE emails (
                 id INTEGER PRIMARY KEY,
                 sender TEXT NOT NULL,
                 subject TEXT NOT NULL,
                 preview TEXT NOT NULL,
                 received_at INTEGER NOT NULL
             );
             CREATE INDEX emails_by_date ON emails (received_at DESC);
             CREATE VIRTUAL TABLE emails_search USING fts5(
                 sender, subject,
                 content = 'emails', content_rowid = 'id',
                 tokenize = 'unicode61 remove_diacritics 2'
             );",
        )
        .expect("schema");

    let mut fake = Fake(12);
    let transaction = connection.transaction().expect("transaction");
    {
        let mut email = transaction
            .prepare(
                "INSERT INTO emails (sender, subject, preview, received_at)
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .expect("insert");
        let mut search = transaction
            .prepare("INSERT INTO emails_search (rowid, sender, subject) VALUES (?1, ?2, ?3)")
            .expect("index");
        for n in 0..EMAILS {
            let sender = format!(
                "{}.{}@{}",
                fake.pick(&FIRST_NAMES),
                fake.pick(&LAST_NAMES),
                fake.pick(&DOMAINS)
            );
            let subject = format!(
                "{} {} número {}",
                fake.pick(&SUBJECT_WORDS),
                fake.pick(&SUBJECT_WORDS),
                fake.next() % 10_000
            );
            let preview = format!(
                "Texto de teste {n} sobre {} e {}. Nada aqui é real.",
                fake.pick(&SUBJECT_WORDS),
                fake.pick(&SUBJECT_WORDS)
            );
            let received_at = 1_800_000_000 - n as i64 * 60;
            email
                .execute(params![sender, subject, preview, received_at])
                .expect("row");
            let id = transaction.last_insert_rowid();
            search
                .execute(params![id, sender, subject])
                .expect("index row");
        }
    }
    transaction.commit().expect("commit");
}

/// Média de uma busca no FTS5 por uma coluna, com os 50 mais novos.
fn searches(connection: &Connection, column: &str, words: &[&str]) -> Duration {
    let mut statement = connection
        .prepare(
            "SELECT e.id, e.sender, e.subject
             FROM emails_search s JOIN emails e ON e.id = s.rowid
             WHERE emails_search MATCH ?1
             ORDER BY e.received_at DESC
             LIMIT 50",
        )
        .expect("search");
    let started = Instant::now();
    let mut found = 0;
    for n in 0..SEARCHES {
        let query = format!("{column}:{}", words[n % words.len()]);
        found += statement
            .query_map([query], |_| Ok(()))
            .expect("search")
            .count();
    }
    assert!(found > 0, "the search found nothing");
    started.elapsed() / SEARCHES as u32
}

/// Percorre a lista toda, 50 por página, do mais novo ao mais velho, e
/// devolve a média de uma página e quantas páginas foram.
fn paginate(connection: &Connection) -> (Duration, usize) {
    let mut statement = connection
        .prepare(
            "SELECT id, sender, subject, received_at FROM emails
             WHERE received_at < ?1
             ORDER BY received_at DESC
             LIMIT ?2",
        )
        .expect("page");
    let started = Instant::now();
    let mut before = i64::MAX;
    let mut pages = 0;
    loop {
        let rows: Vec<i64> = statement
            .query_map(params![before, PAGE], |row| row.get(3))
            .expect("page")
            .map(|row| row.expect("row"))
            .collect();
        let Some(&last) = rows.last() else { break };
        before = last;
        pages += 1;
    }
    assert_eq!(pages, EMAILS.div_ceil(PAGE as usize));
    (started.elapsed() / pages as u32, pages)
}

fn render(measures: &[Measure]) -> String {
    let ms = |duration: Duration| format!("{:.2} ms", duration.as_secs_f64() * 1000.0);
    let mb = |bytes: u64| format!("{:.1} MB", bytes as f64 / 1_000_000.0);
    let mut table = String::new();
    let cache = measures
        .first()
        .map_or(0, |measure| measure.cache_kib / 1000);
    let _ = writeln!(
        table,
        "\n### Custo do SQLCipher em {}: 50 mil e-mails falsos, cache de {cache} MB\n",
        std::env::consts::OS
    );
    table.push_str(
        "| Caso | Inserir tudo | Abrir | Busca por remetente | Busca por assunto | Uma página da lista | Arquivo |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for measure in measures {
        let _ = writeln!(
            table,
            "| {} | {:.2} s | {} | {} | {} | {} | {} |",
            measure.case.label(),
            measure.insert.as_secs_f64(),
            ms(measure.open),
            ms(measure.by_sender),
            ms(measure.by_subject),
            ms(measure.page),
            mb(measure.bytes),
        );
    }
    if let [plain, encrypted] = measures {
        let ratio = |a: Duration, b: Duration| {
            format!("{:+.0}%", (b.as_secs_f64() / a.as_secs_f64() - 1.0) * 100.0)
        };
        let _ = writeln!(
            table,
            "| Diferença | {} | {} | {} | {} | {} | {:+.1}% |",
            ratio(plain.insert, encrypted.insert),
            ratio(plain.open, encrypted.open),
            ratio(plain.by_sender, encrypted.by_sender),
            ratio(plain.by_subject, encrypted.by_subject),
            ratio(plain.page, encrypted.page),
            (encrypted.bytes as f64 / plain.bytes as f64 - 1.0) * 100.0,
        );
        let _ = writeln!(
            table,
            "\nBuscas: média de {SEARCHES}, com os 50 mais novos. Página: média de {} páginas de {PAGE}, a lista inteira.",
            plain.pages
        );
    }
    table
}
