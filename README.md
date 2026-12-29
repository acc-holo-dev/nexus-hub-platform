# NEXUS HUB

Площадка для игроков, авторов и команд. Первый релиз ориентирован на Multi Theft Auto. Сейчас в Git находится запускаемый Rust-каркас. Главная на `http://127.0.0.1:8080/` отвечает HTTP 200 с пустым телом.

## Запустить

Нужны Rust и Cargo. Cargo использует версию из [rust-toolchain.toml](source/rust-toolchain.toml). Для текущего каркаса хватает запуска из корня.

| Среда | Команда |
|---|---|
| Linux и WSL | `./startup.sh serve` |
| Windows PowerShell | `.\startup.cmd serve` |

Откройте `http://127.0.0.1:8080/`. Для остановки нажмите Ctrl+C. Подробности и смена порта в [инструкции запуска](doc/local-run.md). Docker и PostgreSQL для текущего каркаса не требуются. PostgreSQL появится в первом сценарии с аккаунтами.

## Начать работу

1. Откройте [дорожную карту](doc/roadmap.md) и [GitHub Issues](https://github.com/acc-holo-dev/nexus-hub-platform/issues). Проверьте критерии выбранной задачи и связанные PR.
2. Найдите нужную область через [карту проекта](agent/project-map.md). Для ИИ-агента точка входа — [AGENTS.md](AGENTS.md).
3. Создайте ветку от актуальной `dev`. Порядок проверок и передачи изменений описан в [рабочем процессе](agent/workflow.md).

## Архитектура

[Краткое устройство проекта](doc/architecture.md) · [Release Architecture 1.0 и интерактивная карта](doc/release-architecture/README.md) · [Зафиксированные решения](doc/decisions.md)
