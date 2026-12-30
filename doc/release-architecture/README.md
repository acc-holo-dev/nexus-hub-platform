# Release Architecture 1.0

Снимок проектирования от 29 декабря 2026 года. База сравнения — [каркас main 655fe60](https://github.com/acc-holo-dev/nexus-hub-platform/tree/655fe60903a1e9ebbfd67f38d18be5e8af6400fb). Проектируемые пути не требуется создавать заранее. При принятии изменений обновляйте рабочие документы и записывайте существенные решения в [реестр](../decisions.md).

| Материал | Что искать |
|---|---|
| [Основной документ](NEXUS-HUB-Release-Architecture-1.0-RU.md) | Стек, домены, безопасность, запуск, приёмка и план |
| [Интерактивная карта](NEXUS-HUB-Release-Map-1.0.html) | Скачайте HTML и откройте в браузере. Работает офлайн |
| [Дерево](TREE.txt) и [реестр JSON](NEXUS-HUB-Release-Registry-1.0.json) | Путь, назначение, этап и связи каждого проектируемого файла |
| [Файлы CSV](FILES.csv) и [связи CSV](LINKS.csv) | Табличные представления реестра |
| [Маршруты](ROUTES.md) и [данные](DATA.md) | Методы, права, владельцы таблиц и миграции |
| [Матрица требований](TRACEABILITY.md) и [протокол проверки](VERIFICATION.md) | Продуктовые сценарии и воспроизводимые проверки |

Из корня репозитория выполните `python3 doc/release-architecture/verify.py doc/release-architecture`. Python нужен только для проверки архитектурных материалов. Обновление снимка требует синхронного обновления JSON, CSV и вшитых данных карты.

## Финансовая проекция · 31 декабря 2026

[Financial Architecture 1.0](../finance/README.md) добавляет раздел «Финансы · 1.0» в существующую карту. Базовый снимок main не менялся. P09 сохраняет четыре маршрута. Callback использует отдельный обработчик payment.rs без HTML-представления по S05. Основные контракты файлов и рёбер не менялись. В JSON раздел finance привязывает шесть шагов к ID файлов и исходному dev. Номера миграций в снимке проектные.

После правок JSON или шаблона выполните в этом каталоге следующую команду Python 3, затем проверку реестра из корня и браузерный тест из [протокола](VERIFICATION.md).

```sh
python3 -c 'from pathlib import Path as P; import json; data=json.loads(P("NEXUS-HUB-Release-Registry-1.0.json").read_text(encoding="utf-8")); P("NEXUS-HUB-Release-Map-1.0.html").write_text(P("navigator.template").read_text(encoding="utf-8").replace("__DATA__",json.dumps(data,ensure_ascii=False,separators=(",",":")).replace("<","\\u003c")),encoding="utf-8",newline="\n")'
```
