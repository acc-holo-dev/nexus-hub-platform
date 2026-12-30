use std::{
    collections::BTreeMap,
    io::{self, Cursor, Read},
    time::Duration,
};

use nexus_market::resources::{Error, Resources, ScanClaim};
use tokio::sync::watch;
use zip::{CompressionMethod, ZipArchive};

use crate::storage::Storage;

const MAX_FILES: usize = 256;
const MAX_ENTRY: u64 = 16 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024;
const MAX_META: u64 = 128 * 1024;

pub async fn work(resources: Resources, storage: Storage, mut stop: watch::Receiver<bool>) {
    let mut timer = tokio::time::interval(Duration::from_millis(500));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = timer.tick() => {}
        }
        if *stop.borrow() {
            return;
        }
        if scan_one(&resources, &storage).await.is_err() {
            eprintln!("Не удалось обновить очередь проверки ZIP. Проверка повторится.");
            timer.reset_after(Duration::from_secs(3));
        }
    }
}

async fn scan_one(resources: &Resources, storage: &Storage) -> Result<(), Error> {
    let Some(claim) = resources.claim_scan().await? else {
        return Ok(());
    };
    match scan_archive(storage, &claim).await {
        Ok(verdict) => claim.finish(verdict).await,
        Err(()) => {
            eprintln!("Не удалось проверить файл из карантина. Проверка будет повторена.");
            claim.retry().await
        }
    }
}

async fn scan_archive(
    storage: &Storage,
    claim: &ScanClaim,
) -> Result<Result<(), &'static str>, ()> {
    let bytes = storage.read(&claim.archive).await.map_err(|_| ())?;
    tokio::task::spawn_blocking(move || validate(&bytes))
        .await
        .map_err(|_| ())
}

fn validate(bytes: &[u8]) -> Result<(), &'static str> {
    let mut zip =
        ZipArchive::new(Cursor::new(bytes)).map_err(|_| "Файл не является читаемым ZIP.")?;
    if zip.is_empty() || zip.len() > MAX_FILES {
        return Err("ZIP должен содержать от 1 до 256 записей.");
    }
    if zip.offset() != 0
        || zip.has_duplicate_names()
        || zip.has_overlapping_entries().unwrap_or(true)
        || zip.validate_header_consistency().is_err()
    {
        return Err("Структура ZIP неоднозначна или повреждена.");
    }
    let mut paths = BTreeMap::new();
    let mut total = 0;
    let mut meta = Vec::new();

    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|_| "ZIP содержит нечитаемую или зашифрованную запись.")?;
        let directory = entry.is_dir();
        if entry.is_symlink()
            || entry.encrypted()
            || entry.enclosed_name().is_none()
            || !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
            || entry.unix_mode().is_some_and(|mode| {
                let kind = mode & 0o170000;
                kind != 0 && kind != if directory { 0o040000 } else { 0o100000 }
            })
        {
            return Err(
                "ZIP содержит ссылку, специальный файл, шифрование или неподдерживаемое сжатие.",
            );
        }
        let name =
            std::str::from_utf8(entry.name_raw()).map_err(|_| "Некорректное имя файла в ZIP.")?;
        if entry
            .name()
            .map_err(|_| "Некорректное имя файла в ZIP.")?
            .as_ref()
            != name
        {
            return Err("ZIP содержит неоднозначное имя файла.");
        }
        let path = if directory {
            name.strip_suffix('/').unwrap_or(name)
        } else {
            name
        };
        let canonical = canonical_name(path)?;
        if paths
            .insert(canonical.clone(), (!directory).then(|| path.to_owned()))
            .is_some()
        {
            return Err("В ZIP есть повторяющиеся пути.");
        }
        let size = entry.size();
        if size > MAX_ENTRY || (directory && size != 0) || total + size > MAX_TOTAL {
            return Err("Превышен допустимый размер содержимого ZIP.");
        }
        total += size;
        let is_meta = !directory && path == "meta.xml";
        if !directory && !allowed_extension(&canonical) {
            return Err("ZIP содержит тип файла вне первого набора MTA.");
        }
        if is_meta && size > MAX_META {
            return Err("Файл meta.xml превышает 128 КиБ.");
        }
        // Читаем запись целиком для проверки CRC. На диск содержимое не распаковывается.
        let mut limited = (&mut entry).take(size + 1);
        let actual = if is_meta {
            limited.read_to_end(&mut meta).map(|size| size as u64)
        } else {
            io::copy(&mut limited, &mut io::sink())
        }
        .map_err(|_| "Файл в ZIP повреждён.")?;
        if actual != size {
            return Err("Размер записи ZIP не совпадает с заявленным.");
        }
    }

    for path in paths.keys() {
        for (index, _) in path.match_indices('/') {
            if paths.get(&path[..index]).is_some_and(Option::is_some) {
                return Err("Один путь используется как файл и каталог.");
            }
        }
    }
    validate_meta(&meta, &paths)
}

fn canonical_name(name: &str) -> Result<String, &'static str> {
    if name.len() > 200
        || name.split('/').any(|part| {
            part.is_empty()
                || part.ends_with([' ', '.'])
                || part.starts_with(' ')
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._- ".contains(&byte))
                || reserved_name(part)
        })
    {
        return Err("ZIP содержит недопустимый путь.");
    }
    Ok(name.to_ascii_lowercase())
}

fn reserved_name(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|suffix| suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit())
        })
}

fn allowed_extension(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext,
            "lua"
                | "xml"
                | "map"
                | "json"
                | "cfg"
                | "txt"
                | "md"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "dds"
                | "dff"
                | "txd"
                | "col"
                | "ifp"
                | "ogg"
                | "wav"
                | "mp3"
                | "html"
                | "css"
                | "js"
                | "ttf"
                | "otf"
        )
    })
}

fn validate_meta(
    meta: &[u8],
    paths: &BTreeMap<String, Option<String>>,
) -> Result<(), &'static str> {
    if meta.is_empty() {
        return Err("В корне ZIP нужен файл meta.xml.");
    }
    let text = std::str::from_utf8(meta).map_err(|_| "meta.xml должен быть в UTF-8.")?;
    let document = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .map_err(|_| "meta.xml повреждён или содержит неподдерживаемую разметку.")?;
    let root = document.root_element();
    if !root.has_tag_name("meta") {
        return Err("Корневой элемент meta.xml должен называться meta.");
    }
    for entry in root.children().filter(|node| node.is_element()) {
        if matches!(
            entry.tag_name().name(),
            "script" | "file" | "map" | "config"
        ) {
            let name = entry
                .attribute("src")
                .ok_or("В meta.xml отсутствует атрибут src.")?;
            let normalized = canonical_name(name)?;
            if paths.get(&normalized).and_then(Option::as_deref) != Some(name) {
                return Err("meta.xml ссылается на отсутствующий файл.");
            }
        }
    }
    Ok(())
}
