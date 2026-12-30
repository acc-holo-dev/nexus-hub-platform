# Где искать нужную часть проекта

| Задача | Текущее место | Целевой контракт |
|---|---|---|
| Запуск, порт, завершение | [startup.sh](../startup.sh), [startup.cmd](../startup.cmd), [main.rs](../source/server/main.rs) | [Локальный запуск](../doc/local-run.md), эксплуатация в Release Architecture |
| Сборка и проверки | [Cargo.toml](../source/Cargo.toml), [CI](../.github/workflows/ci.yml) | [Рабочий процесс](workflow.md), контрольные условия выпуска |
| Аккаунт, сессия и профиль | [HTTP аккаунтов](../source/server/http/accounts.rs), [HTTP профиля](../source/server/http/profile.rs), [people/identity](../source/module/people/src/identity/mod.rs) | [Аккаунты](../doc/accounts.md), [маршруты](../doc/release-architecture/ROUTES.md), [данные](../doc/release-architecture/DATA.md) |
| Верхняя панель, левое меню, тема | [Базовый шаблон](../source/web/layouts/base.html), полноценная оболочка запланирована | [Интерфейс](../doc/interface.md) |
| Бесплатная публикация MTA | [Модуль market](../source/module/market/src/resources/mod.rs), [HTTP](../source/server/http/resources.rs) | [Как опубликовать](../doc/publication.md) |
| Торговля, права и финансы | [План #26 и очередь разработки](../doc/finance/README.md), реализация по отдельным задачам | [Границы](../doc/finance/architecture.md), [учёт](../doc/finance/accounting.md), [приёмка](../doc/finance/acceptance.md), [восстановление](../doc/finance/recovery.md) |
| Сообщество | Запланированные области | [Проект релиза](../doc/release-architecture/README.md), [матрица требований](../doc/release-architecture/TRACEABILITY.md) |
| Найти владельца файла и обратные связи | Для действующего кода используйте поиск в Git | Скачайте [офлайн-карту](../doc/release-architecture/NEXUS-HUB-Release-Map-1.0.html) и откройте её в браузере |

Откройте карточку файла в карте и посмотрите, откуда он вызывается, какие таблицы использует и каким сценарием проверяется. В режиме «main» отображается снимок, на котором спроектировали версию 1.0. Текущий состав ветки проверяется командой `git ls-files`.

Для денежной операции проследите запрос до владельца SQL, подтверждения провайдера, устойчивого ключа и права пользователя. Проверьте повтор, аварийное завершение, сверку и отказ доступа. Не используйте проектные номера SQL поверх действующей БД. В карте откройте «Финансы · 1.0» и выберите Issue. До отдельного допуска используйте изолированный Mock.
