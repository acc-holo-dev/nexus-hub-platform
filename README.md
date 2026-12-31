# NEXUS HUB

[Аудит main и порядок устранения проблем](doc/audit.md) · [Единая схема PostgreSQL](source/database/schema.sql) · [Правила PR в main](agent/workflow.md)

Площадка для игроков, авторов и команд. Первый релиз ориентирован на Multi Theft Auto. Локальный сценарий включает регистрацию, вход, кабинет и публичный профиль. Данные и сеансы сохраняются в PostgreSQL.

## Запустить

Нужны Rust и нативная PostgreSQL 16 или новее. Подготовьте базу и задайте `NEXUS_DATABASE_URL` и `NEXUS_MAILBOX_DIR` по [инструкции запуска](doc/local-run.md). Cargo использует версию из [rust-toolchain.toml](source/rust-toolchain.toml).

| Среда | Команда |
|---|---|
| Linux и WSL | `./startup.sh serve` |
| Windows PowerShell | `.\startup.cmd serve` |

Откройте `http://127.0.0.1:8080/`. Для остановки нажмите Ctrl+C. Docker не требуется. Для регистрации используется локальный ящик с одноразовыми ссылками.

Подтверждённый автор может загрузить бесплатный ресурс MTA. [Порядок публикации и модерации](doc/publication.md) описывает работу автора, модератора и гостя.

## Начать работу

1. Откройте [дорожную карту](doc/roadmap.md) и [GitHub Issues](https://github.com/acc-holo-dev/nexus-hub-platform/issues). Проверьте критерии выбранной задачи и связанные PR.
2. Найдите нужную область через [карту проекта](agent/project-map.md). Для ИИ-агента точка входа — [AGENTS.md](AGENTS.md).
3. Создайте ветку от актуальной `main`. Порядок проверок и передачи изменений описан в [рабочем процессе](agent/workflow.md).

## Архитектура

[Краткое устройство проекта](doc/architecture.md) · [Release Architecture 1.0 и интерактивная карта](doc/release-architecture/README.md) · [Зафиксированные решения](doc/decisions.md)
