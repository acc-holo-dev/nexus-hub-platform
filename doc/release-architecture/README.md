# Release Architecture 1.0

Снимок [main 0f5164f](https://github.com/acc-holo-dev/nexus-hub-platform/tree/0f5164f3d132e330b1ede19c00d2d2c9860d8fb8) после #34. Проекция обновлена 31 декабря 2026 года. Действующие решения — в [реестре](../decisions.md) и [аудите](../audit.md). «Вне карты» указывает на отсутствие соответствия. Существующие исходники, документы и тесты сохраняются до явного решения.

| Материал | Что искать |
|---|---|
| [Основной документ](NEXUS-HUB-Release-Architecture-1.0-RU.md) | Стек, домены, безопасность, запуск, приёмка и план |
| [Интерактивная карта](NEXUS-HUB-Release-Map-1.0.html) | Скачайте HTML и откройте в браузере. Работает офлайн |
| [Дерево](TREE.txt) и [реестр JSON](NEXUS-HUB-Release-Registry-1.0.json) | Путь, назначение, этап и связи каждого проектируемого файла |
| [Файлы CSV](FILES.csv) и [связи CSV](LINKS.csv) | Табличные представления реестра |
| [Маршруты](ROUTES.md) и [данные](DATA.md) | Методы, права, владельцы таблиц и схема |
| [Матрица требований](TRACEABILITY.md) и [протокол проверки](VERIFICATION.md) | Продуктовые сценарии и воспроизводимые проверки |

Из корня репозитория выполните `python3 doc/release-architecture/verify.py doc/release-architecture`. Python нужен только для проверки архитектурных материалов. Обновление снимка требует синхронного обновления JSON, CSV и вшитых данных карты.

## Финансовая проекция · 31 декабря 2026

[Financial Architecture 1.0](../finance/README.md) описывает шесть будущих шагов. Карточка F018 объединяет схему данных, F070 отвечает за её применение. Список 140 таблиц отражает долгосрочную цель.

После правок JSON или шаблона выполните в этом каталоге следующую команду Python 3, затем проверку реестра из корня и браузерный тест из [протокола](VERIFICATION.md).

```sh
python3 -c 'from pathlib import Path as P; import json; data=json.loads(P("NEXUS-HUB-Release-Registry-1.0.json").read_text(encoding="utf-8")); P("NEXUS-HUB-Release-Map-1.0.html").write_text(P("navigator.template").read_text(encoding="utf-8").replace("__DATA__",json.dumps(data,ensure_ascii=False,separators=(",",":")).replace("<","\\u003c")),encoding="utf-8",newline="\n")'
```
