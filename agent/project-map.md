# Где искать нужную часть проекта

| Задача | Текущее место | Целевой контракт |
|---|---|---|
| Технические долги и зависимости | [Аудит](../doc/audit.md) | [План](../doc/roadmap.md) |
| Схема PostgreSQL | [Единый файл](../source/database/schema.sql), [запуск](../source/server/db.rs) | [Совместимость](../doc/local-run.md) |
| Запуск, порт, завершение | [startup.sh](../startup.sh), [startup.cmd](../startup.cmd), [main.rs](../source/server/main.rs) | [Локальный запуск](../doc/local-run.md), эксплуатация в Release Architecture |
| Сборка и проверки | [Cargo.toml](../source/Cargo.toml), [CI](../.github/workflows/ci.yml) | [Рабочий процесс](workflow.md), контрольные условия выпуска |
| Аккаунт, сессия и профиль | [HTTP аккаунтов](../source/server/http/accounts.rs), [HTTP профиля](../source/server/http/profile.rs), [people/identity](../source/module/people/src/identity/mod.rs) | [Аккаунты](../doc/accounts.md), [маршруты](../doc/release-architecture/ROUTES.md), [данные](../doc/release-architecture/DATA.md) |
| Верхняя панель, левое меню, тема | [Базовый шаблон](../source/web/layouts/base.html), [ссылки](../source/web/partials/sections.html), [модель](../source/server/view.rs), [тема и клавиатура](../source/web/scripts/shell.js) | [Интерфейс](../doc/interface.md) |
| Каталог MTA и обложки | [Загрузка и каталог](../source/server/http/resources.rs), [обработка изображений](../source/server/http/covers.rs), [запросы](../source/module/market/src/resources/storage.rs) | [Контракт](../doc/interface.md) |
| Списки и переходы | [Границы страницы](../source/module/foundation/src/lib.rs), [кнопка](../source/web/partials/pagination.html) | [Интерфейс](../doc/interface.md) |
| Проверка ZIP | [Процесс и очередь](../source/server/jobs/scan.rs), [проверка содержимого](../source/server/jobs/scan/validate.rs) | [Публикация](../doc/publication.md) |
| Бесплатная публикация MTA | [Модуль market](../source/module/market/src/resources/mod.rs), [HTTP](../source/server/http/resources.rs) | [Как опубликовать](../doc/publication.md) |
| Денежный журнал Mock | [Копейки и округление](../source/module/foundation/src/money.rs), [запись](../source/module/money/src/finance/ledger.rs), [тест](../source/module/money/tests/ledger.rs) | [Контракт и ограничения](../doc/finance/accounting.md) |
| Заказ Mock #28 | [HTTP](../source/server/http/checkout.rs), [снимок](../source/module/market/src/commerce.rs), [реестр](../source/server/payments.rs), [проверка](../source/tests/native_checkout.py) | [Приёмка](../doc/finance/acceptance.md) |
| Подтверждение и выдача #29 | [P09](../source/server/http/payment.rs), [транзакция](../source/server/flows/complete_order.rs), [проводки](../source/module/money/src/finance/settlement.rs), [права](../source/module/market/src/commerce/entitlements.rs), [библиотека](../source/server/http/library.rs) | [Жизненный цикл](../doc/finance/lifecycle.md) |
| Кабинет покупателя #55 | [Проекция заказов и библиотеки](../source/module/market/src/commerce/buyer.rs), [HTTP](../source/server/http/library.rs) | [Контракт](../doc/interface.md) |
| Споры и возвраты #30 | [Сценарий](../source/server/flows/refund.rs), [сторно](../source/module/money/src/finance/refund.rs), [проверки](../source/tests/native_refund.py) | [Учёт](../doc/finance/accounting.md) |
| Выплаты Mock #31 | [HTTP](../source/server/http/payouts.rs), [резерв](../source/module/money/src/finance/payouts.rs), [сверка](../source/module/money/src/finance/reconcile.rs), [старт](../source/server/jobs/reconcile.rs), [сценарий](../source/tests/native_payout.py) | [Контроль](../doc/finance/accounting.md) |
| Приёмка Mock #32 | [Отчёт](../source/server/http/finance.rs), [прогон](../source/tests/finance_acceptance.py) | [Результаты и пределы](../doc/finance/demo.md) |
| Закрытие расчётов Mock #45 | [Решения по спорам](../source/server/flows/refund.rs), [доплата](../source/module/money/src/finance/payouts.rs), [восстановление](../source/server/flows/complete_order.rs) | [Порядок сверки](../doc/finance/demo.md) |
| Торговля, права и финансы | [План #26 и очередь разработки](../doc/finance/README.md), реализация по отдельным задачам | [Границы](../doc/finance/architecture.md), [учёт](../doc/finance/accounting.md), [приёмка](../doc/finance/acceptance.md), [восстановление](../doc/finance/recovery.md) |
| Административная область #57 | [HTTP](../source/server/http/admin.rs), [роли и аудит](../source/module/people/src/admin.rs), [выплаты](../source/module/money/src/finance/admin.rs) | [Контракт](../doc/interface.md) |
| Поддержка P27 #59 | [HTTP](../source/server/http/support.rs), [заявки и права](../source/module/people/src/support.rs), [сценарий](../source/tests/native_support.py) | [Контракт](../doc/interface.md) |
| Гостевая поддержка #61 | [HTTP](../source/server/http/support/guest.rs), [почта и гостевой доступ](../source/module/people/src/support/guest.rs), [сценарий](../source/tests/native_guest_support.py) | [Контракт](../doc/interface.md) |
| Вложения поддержки #63 | [HTTP](../source/server/http/support/attachments.rs), [хранилище](../source/module/people/src/support/attachments.rs), [приёмка](../source/tests/native_support_files.py) | [Контракт](../doc/interface.md) |
| Уведомления поддержки P25 #65 | [HTTP](../source/server/http/notifications.rs), [хранилище](../source/module/people/src/notifications.rs), [приёмка](../source/tests/native_notifications.py) | [Контракт](../doc/interface.md) |
| Гостевые уведомления P25 #67 | [Гостевой HTTP](../source/server/http/support/guest.rs), [хранилище](../source/module/people/src/notifications.rs), [приёмка](../source/tests/native_notifications.py) | [Контракт](../doc/interface.md) |
| Автообновление P25 #69 | [SSE](../source/server/http/notifications/live.rs), [браузер](../source/web/scripts/notifications.js), [приёмка](../source/tests/native_notifications.py) | [Контракт](../doc/interface.md) |
| Настройки каналов P25 #71 | [HTTP](../source/server/http/notifications/preferences.rs), [хранилище](../source/module/people/src/notifications/preferences.rs), [приёмка](../source/tests/native_notifications.py) | [Контракт](../doc/interface.md) |
| Доставка почты P25 #73 | [SMTP-воркер](../source/server/jobs/notification_email.rs), [очередь](../source/module/people/src/notifications/email.rs), [приёмка](../source/tests/native_notification_email.py) | [Запуск](../doc/local-run.md#smtp-для-уведомлений-p25), [контракт](../doc/interface.md) |
| Подтверждения по SMTP #75 | [Письма](../source/server/mailbox.rs), [SMTP](../source/server/mailbox/smtp.rs), [приёмка](../source/tests/native_confirmation_email.py) | [Публичный запуск](../doc/local-run.md#подтверждения-на-публичном-сайте), [контракт](../doc/interface.md) |
| Сообщество | Запланированные области | [Проект релиза](../doc/release-architecture/README.md), [матрица требований](../doc/release-architecture/TRACEABILITY.md) |
| Найти владельца файла и обратные связи | Для действующего кода используйте поиск в Git | Скачайте [офлайн-карту](../doc/release-architecture/NEXUS-HUB-Release-Map-1.0.html) и откройте её в браузере |

В режиме «main» виден исходный снимок 0f5164f после #34. Для актуального состава используйте `git ls-files`. Пути вне целевой карты не подлежат автоматическому удалению. Карту и статус реализации проверяйте отдельно.

Для денежной операции проследите запрос до владельца SQL, подтверждения провайдера, устойчивого ключа и права пользователя. Проверьте повтор, аварийное завершение, сверку и отказ доступа. Сверяйте целевой словарь с действующей схемой PostgreSQL. В карте откройте «Финансы · 1.0» и выберите Issue. До отдельного допуска используйте изолированный Mock.
