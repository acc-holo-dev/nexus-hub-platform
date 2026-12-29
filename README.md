# NEXUS HUB

Рабочий каркас игрового сообщества на Rust. Главная, регистрация, вход, публичный профиль и личный кабинет используют одну оболочку и PostgreSQL. Первый сценарий работает без Docker и Node.js.

## Первый запуск

Установите Rust через rustup и подготовьте PostgreSQL с базой и пользователем. Передайте строку подключения через `DATABASE_URL` или скопируйте `source/config/local.env.example` в `source/config/local.env` и заполните значения.

| Действие | Linux и WSL | Windows PowerShell |
|---|---|---|
| Применить миграции | `./startup.sh migrate` | `.\startup.cmd migrate` |
| Запустить сайт | `./startup.sh` | `.\startup.cmd` |

Откройте **http://127.0.0.1:8080**. Зарегистрируйтесь, откройте кабинет и измените отображаемое имя. Публичный профиль доступен по ссылке из кабинета.

- [Установка и диагностика](document/local-run.md)
- [Архитектура и добавление модулей](document/architecture.md)
- [Маршруты, права и сессии](document/accounts.md)
- [Навигация и интерфейс](document/interface.md)
- [Правила для исполнителей](agent/README.md)

В CI есть проверка нативного запуска с PostgreSQL на Linux и сборки через `startup.cmd` на Windows.
