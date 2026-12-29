# Словарь данных · целевая схема

## internal.config_acks

Владелец — platform. Файл — `source/server/flows/settings.rs`. Миграция — `source/database/migrations/0003_outbox.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | generation bigint<br>instance_id text<br>status text<br>seen_at timestamptz<br>reason_code text nullable |
| Ключи | PK(generation,instance_id) |
| Индексы | (seen_at) |
| Хранение | 30 дней для подтверждений процессов при чтении технического TOML. Бизнес-ревизии подтверждаются отдельно через ops.settings_rollout |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## internal.consumer_receipts

Владелец — platform. Файл — `source/server/jobs/outbox.rs`. Миграция — `source/database/migrations/0003_outbox.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | event_id uuid<br>consumer text<br>handled_at timestamptz<br>result_code text |
| Ключи | PK(event_id,consumer)<br>FK(event_id) references internal.outbox |
| Индексы | (consumer,handled_at) |
| Хранение | Вместе с записью outbox; платёжный ключ хранится независимо |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## internal.jobs

Владелец — platform. Файл — `source/server/jobs.rs`. Миграция — `source/database/migrations/0002_jobs.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>kind text<br>state text<br>priority smallint<br>payload jsonb<br>dedupe_key text nullable<br>attempt int<br>lease_until timestamptz nullable<br>fence bigint<br>run_after timestamptz<br>config_generation bigint<br>last_error text nullable<br>created_at timestamptz |
| Ключи | PK(id)<br>UNIQUE(kind,dedupe_key) WHERE dedupe_key IS NOT NULL<br>CHECK attempt >= 0<br>CHECK state in queued/running/failed/done |
| Индексы | (priority DESC,run_after,id) WHERE state = queued<br>(lease_until) WHERE state = running |
| Хранение | 30 дней успешно завершённые, провалы до завершения разбора |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## internal.outbox

Владелец — platform. Файл — `source/server/jobs/outbox.rs`. Миграция — `source/database/migrations/0003_outbox.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>type text<br>aggregate_id uuid<br>aggregate_seq bigint<br>payload jsonb<br>committed_at timestamptz<br>namespace text |
| Ключи | PK(id)<br>UNIQUE(namespace,aggregate_id,aggregate_seq) |
| Индексы | (committed_at,id) |
| Хранение | 30 дней после подтверждения всех обязательных получателей |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## market.activations

Владелец — market/licensing. Файл — `source/module/market/src/licensing/activation.rs`. Миграция — `source/database/migrations/0018_market_licensing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>license_id uuid<br>installation_id uuid<br>integration_id uuid<br>state text<br>created_at timestamptz<br>last_seen_at timestamptz |
| Ключи | PK(id)<br>UQ(license_id,installation_id)<br>FK(license_id) → market.licenses.id |
| Индексы | (license_id,state,id)<br>(integration_id,installation_id) |
| Хранение | Предлагаемый предел 90 дней для связанных с участником событий. Агрегаты хранятся отдельно. |
| Ограничения | Нет публичных привязок к игровым серверам. Лимит активных записей под блокировкой лицензии. |

## market.attribute_specs

Владелец — market/catalog. Файл — `source/module/market/src/catalog/taxonomy.rs`. Миграция — `source/database/migrations/0009_catalog.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>category_id uuid<br>code text<br>version int<br>kind text<br>rules jsonb<br>is_filter bool |
| Ключи | PK(id)<br>FK(category_id) → market.categories.id<br>UQ(category_id,code,version) |
| Индексы | (category_id,code,version DESC) |
| Хранение | Сохранять использованные редакции по сроку связанных операций. Старые неиспользованные редакции можно архивировать. |
| Ограничения | Поддерживаемые типы только из реестра. rules проверяются при записи. |

## market.cart_items

Владелец — market/commerce. Файл — `source/module/market/src/commerce/cart.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | buyer_id uuid<br>offer_id uuid<br>quantity int<br>added_at timestamptz |
| Ключи | PK(buyer_id,offer_id)<br>FK(buyer_id) → market.carts.buyer_id<br>FK(offer_id) → market.offers.id |
| Индексы | (offer_id) |
| Хранение | Предлагаемый предел 30 дней после утраты актуальности. Исключить открытые споры и расследования. |
| Ограничения | quantity ≥ 1 |

## market.carts

Владелец — market/commerce. Файл — `source/module/market/src/commerce/cart.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | buyer_id uuid<br>version bigint<br>updated_at timestamptz |
| Ключи | PK(buyer_id) |
| Индексы | (updated_at) |
| Хранение | Предлагаемый предел 30 дней после утраты актуальности. Исключить открытые споры и расследования. |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## market.categories

Владелец — market/catalog. Файл — `source/module/market/src/catalog/taxonomy.rs`. Миграция — `source/database/migrations/0009_catalog.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>game_id uuid<br>parent_id uuid?<br>slug text<br>title text<br>position int<br>active bool |
| Ключи | PK(id)<br>FK(game_id) → market.games.id<br>FK(parent_id) → market.categories.id<br>UQ(game_id,slug) |
| Индексы | (game_id,parent_id,position,id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Родитель в той же игре. Транзакционная проверка отсутствия циклов. |

## market.entitlements

Владелец — market/commerce. Файл — `source/module/market/src/commerce/entitlements.rs`. Миграция — `source/database/migrations/0011_orders.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>buyer_id uuid<br>product_id uuid<br>source_line_id uuid?<br>source_kind text<br>source_key text<br>granted_at timestamptz<br>expires_at timestamptz?<br>updates_until timestamptz?<br>revoked_at timestamptz?<br>reason_code text? |
| Ключи | PK(id)<br>UQ(buyer_id,product_id,source_kind,source_key)<br>FK(product_id) → market.products.id<br>FK(source_line_id) → market.order_lines.id |
| Индексы | (buyer_id,product_id,granted_at DESC) WHERE revoked_at IS NULL |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Отзыв сохраняет другие действующие права. Cashback и XP не являются источником права сами по себе. |

## market.favorites

Владелец — market/catalog. Файл — `source/module/market/src/catalog/favorites.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>product_id uuid<br>created_at timestamptz |
| Ключи | PK(account_id,product_id)<br>FK(product_id) → market.products.id |
| Индексы | (product_id)<br>(account_id,created_at DESC,product_id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Создание и удаление идемпотентны. |

## market.file_objects

Владелец — market/resources. Файл — `source/module/market/src/resources/versions.rs`. Миграция — `source/database/migrations/0012_files.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>storage_key text<br>object_version text<br>digest bytea<br>size_bytes bigint<br>media_type text<br>state text<br>scan_engine text?<br>scan_policy_version bigint?<br>scanned_at timestamptz? |
| Ключи | PK(id)<br>UQ(storage_key,object_version) |
| Индексы | (state,scanned_at)<br>(digest,size_bytes) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Неизменяемый ключ и версия. Положительный размер и хеш профиля хранилища. Дедупликация не подтверждает права. |

## market.games

Владелец — market/catalog. Файл — `source/module/market/src/catalog/games/mod.rs`. Миграция — `source/database/migrations/0009_catalog.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>code text<br>title text<br>status text<br>public_id uuid |
| Ключи | PK(id)<br>UQ(code)<br>UQ(public_id) |
| Индексы | По PK и UNIQUE |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | code соответствует slug<br>status ∈ {enabled,disabled} |

## market.library_entries

Владелец — market/commerce. Файл — `source/module/market/src/commerce/entitlements.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | buyer_id uuid<br>product_id uuid<br>hidden bool<br>collection_id uuid?<br>archived_at timestamptz?<br>saved_at timestamptz |
| Ключи | PK(buyer_id,product_id)<br>FK(product_id) → market.products.id |
| Индексы | (buyer_id,hidden,saved_at DESC,product_id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Библиотека описывает представление. Доступ определяется entitlement. |

## market.licenses

Владелец — market/licensing. Файл — `source/module/market/src/licensing/activation.rs`. Миграция — `source/database/migrations/0018_market_licensing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>entitlement_id uuid<br>policy_snapshot jsonb<br>state text<br>valid_until timestamptz?<br>revocation_seq bigint<br>last_changed_at timestamptz |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(entitlement_id)<br>FK(entitlement_id) → market.entitlements.id |
| Индексы | (state,valid_until,id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Лицензия ссылается на право. Отзыв права отзывает связанные лицензии. |

## market.metrics_daily

Владелец — market/resources. Файл — `source/module/market/src/resources/analytics.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | product_id uuid<br>day date<br>dimensions jsonb<br>dimension_key text<br>counters jsonb<br>updated_at timestamptz |
| Ключи | PK(product_id,day,dimension_key)<br>FK(product_id) → market.products.id |
| Индексы | (day,product_id) |
| Хранение | Предлагаемый предел 90 дней для связанных с участником событий. Агрегаты хранятся отдельно. |
| Ограничения | Любая публичная выдача только агрегатами. Незначимые группы подавляются. |

## market.offers

Владелец — market/commerce. Файл — `source/module/market/src/commerce/cart.rs`. Миграция — `source/database/migrations/0011_orders.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>product_id uuid<br>model text<br>edition text<br>currency char(3)<br>active bool<br>terms_version bigint<br>terms jsonb<br>unit_minor bigint |
| Ключи | PK(id)<br>UQ(public_id)<br>FK(product_id) → market.products.id |
| Индексы | (product_id,active,edition) |
| Хранение | Сохранять использованные редакции по сроку связанных операций. Старые неиспользованные редакции можно архивировать. |
| Ограничения | unit_minor ≥ 0<br>валюты из справочника<br>действующая версия условий меняется атомарно. |

## market.order_lines

Владелец — market/commerce. Файл — `source/module/market/src/commerce/orders.rs`. Миграция — `source/database/migrations/0011_orders.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>order_id uuid<br>offer_id uuid<br>product_id uuid<br>quantity int<br>gross_minor bigint<br>discount_minor bigint<br>net_minor bigint<br>terms_snapshot jsonb |
| Ключи | PK(id)<br>FK(order_id) → market.orders.id<br>FK(offer_id) → market.offers.id<br>FK(product_id) → market.products.id |
| Индексы | (order_id,id)<br>(product_id,id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | net_minor = gross_minor − discount_minor ≥ 0<br>quantity ≥ 1<br>snapshot неизменяем после фиксации. |

## market.orders

Владелец — market/commerce. Файл — `source/module/market/src/commerce/orders.rs`. Миграция — `source/database/migrations/0011_orders.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>buyer_id uuid<br>currency char(3)<br>state text<br>quote_version bigint<br>due_minor bigint<br>client_key text<br>created_at timestamptz<br>expires_at timestamptz<br>confirmed_at timestamptz? |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(buyer_id,client_key) |
| Индексы | (buyer_id,created_at DESC,id)<br>(expires_at,id) WHERE state=awaiting_funds |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Сумма ≥ 0. Повтор client_key с другими параметрами отклоняется. |

## market.plan_versions

Владелец — market/commerce. Файл — `source/module/market/src/commerce/subscriptions.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>version bigint<br>name text<br>price_minor bigint<br>currency char(3)<br>interval_days int<br>capabilities jsonb<br>active bool |
| Ключи | PK(id,version) |
| Индексы | (active,id) |
| Хранение | Сохранять использованные редакции по сроку связанных операций. Старые неиспользованные редакции можно архивировать. |
| Ограничения | Цена ≥ 0. Массив преимуществ проверяется через реестр, изменение не даёт роли. |

## market.price_rules

Владелец — market/commerce. Файл — `source/module/market/src/commerce/pricing.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>version bigint<br>kind text<br>scope jsonb<br>valid_from timestamptz<br>valid_until timestamptz?<br>priority int<br>conditions jsonb<br>funding jsonb |
| Ключи | PK(id,version) |
| Индексы | (kind,valid_from,valid_until) |
| Хранение | Сохранять использованные редакции по сроку связанных операций. Старые неиспользованные редакции можно архивировать. |
| Ограничения | Детерминированное совмещение. Числа и лимиты валидируются до активации. |

## market.product_categories

Владелец — market/catalog. Файл — `source/module/market/src/catalog/taxonomy.rs`. Миграция — `source/database/migrations/0009_catalog.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | product_id uuid<br>category_id uuid<br>attributes jsonb |
| Ключи | PK(product_id,category_id)<br>FK(product_id) → market.products.id<br>FK(category_id) → market.categories.id |
| Индексы | (category_id,product_id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Схема атрибутов фиксируется редакцией спецификации. |

## market.product_links

Владелец — market/catalog. Файл — `source/module/market/src/catalog/taxonomy.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | product_id uuid<br>target_product_id uuid<br>kind text<br>min_version text?<br>max_version text? |
| Ключи | PK(product_id,target_product_id,kind)<br>FK обоих полей → market.products.id |
| Индексы | (target_product_id,kind,product_id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Запрет ссылки на себя. Диапазон версий проверяет владелец. Цикл зависимости исключить при публикации. |

## market.product_members

Владелец — market/resources. Файл — `source/module/market/src/resources/revisions.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | product_id uuid<br>account_id uuid<br>role text<br>assigned_at timestamptz<br>revoked_at timestamptz? |
| Ключи | PK(product_id,account_id,role,assigned_at)<br>FK(product_id) → market.products.id |
| Индексы | (account_id,product_id) WHERE revoked_at IS NULL |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Роли продукта действуют в пределах ресурса. Права команды проверяются отдельно. |

## market.product_revisions

Владелец — market/resources. Файл — `source/module/market/src/resources/revisions.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>product_id uuid<br>revision_no bigint<br>title text<br>summary text<br>body_blocks jsonb<br>support jsonb<br>moderation_state text<br>creator_id uuid<br>submitted_at timestamptz?<br>activated_at timestamptz? |
| Ключи | PK(id)<br>UQ(product_id,revision_no)<br>UQ(product_id,id)<br>FK(product_id) → market.products.id |
| Индексы | (product_id,revision_no DESC)<br>(moderation_state,submitted_at,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Сохранённая публичная редакция неизменяема. FK на публичную редакцию составной (id,public_revision_id). |

## market.products

Владелец — market/resources. Файл — `source/module/market/src/catalog/favorites.rs`. Миграция — `source/database/migrations/0009_catalog.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>slug text<br>owner_account_id uuid?<br>owner_team_id uuid?<br>product_kind text<br>state text<br>support_state text<br>title text<br>summary text<br>public_revision_id uuid?<br>created_at timestamptz<br>published_at timestamptz? |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(slug) |
| Индексы | (published_at DESC,id DESC) WHERE state=published<br>(owner_account_id,created_at DESC)<br>(owner_team_id,created_at DESC) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Ровно один тип владельца. Текущая редакция принадлежит ресурсу. Дополнительный FK вводится после создания редакций. |

## market.promo_claims

Владелец — market/commerce. Файл — `source/module/market/src/commerce/cart.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | rule_id uuid<br>rule_version bigint<br>buyer_id uuid<br>order_id uuid<br>state text<br>held_until timestamptz? |
| Ключи | PK(rule_id,rule_version,order_id)<br>FK(rule_id,rule_version) → market.price_rules(id,version)<br>FK(order_id) → market.orders.id |
| Индексы | (rule_id,rule_version,buyer_id,state)<br>(held_until) WHERE state=held |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Лимиты проверяются под той же блокировкой правила. Персональный одноразовый промокод имеет уникальность по получателю. |

## market.retrieval_proofs

Владелец — market/resources. Файл — `source/module/market/src/resources/delivery.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>product_id uuid<br>version_id uuid<br>kind text<br>created_at timestamptz<br>revoked_at timestamptz? |
| Ключи | PK(id)<br>UQ(account_id,version_id,kind)<br>FK(product_id) → market.products.id<br>FK(version_id) → market.versions.id |
| Индексы | (product_id,account_id,created_at DESC) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Вид доказательства purchase или authenticated_download. Передача пользователю всех байтов не выводится из открытия HTTP-потока. |

## market.reviews

Владелец — market/resources. Файл — `source/module/market/src/resources/reviews.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>product_id uuid<br>reviewer_id uuid<br>proof_id uuid<br>rating smallint<br>body_md text<br>state text<br>revision_no bigint<br>edited_at timestamptz |
| Ключи | PK(id)<br>UQ(product_id,reviewer_id)<br>FK(product_id) → market.products.id<br>FK(proof_id) → market.retrieval_proofs.id |
| Индексы | (product_id,state,edited_at DESC,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | rating от 1 до 5. proof подтверждает ту же пару покупателя и продукта. |

## market.service_cases

Владелец — market/commerce. Файл — `source/module/market/src/commerce/services.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>order_id uuid<br>buyer_id uuid<br>seller_snapshot jsonb<br>scope_revision bigint<br>state text<br>created_at timestamptz |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(order_id)<br>FK(order_id) → market.orders.id |
| Индексы | (buyer_id,state,created_at DESC) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Договор фиксируется редакцией. После начала правка ТЗ через двустороннее согласование. |

## market.service_changes

Владелец — market/commerce. Файл — `source/module/market/src/commerce/services.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>case_id uuid<br>from_version bigint<br>to_version bigint<br>next_terms jsonb<br>buyer_agreed_at timestamptz?<br>seller_agreed_at timestamptz?<br>applied_at timestamptz? |
| Ключи | PK(id)<br>UQ(case_id,to_version)<br>FK(case_id) → market.service_cases.id |
| Индексы | (case_id,from_version) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Применить один раз при совпадении текущей редакции. После подписи JSON не меняется. |

## market.service_milestones

Владелец — market/commerce. Файл — `source/module/market/src/commerce/services.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>case_id uuid<br>seq int<br>amount_minor bigint<br>state text<br>terms jsonb<br>due_at timestamptz<br>presented_at timestamptz?<br>accepted_at timestamptz? |
| Ключи | PK(id)<br>UQ(case_id,seq)<br>FK(case_id) → market.service_cases.id |
| Индексы | (state,due_at,id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Доли и частичные возвраты ограничены резервом этапа. |

## market.subscriptions

Владелец — market/commerce. Файл — `source/module/market/src/commerce/subscriptions.rs`. Миграция — `source/database/migrations/0017_market_commerce.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>buyer_id uuid<br>plan_id uuid<br>plan_version bigint<br>provider_ref text?<br>valid_from timestamptz<br>valid_until timestamptz<br>renewal_mode text<br>state text<br>order_line_id uuid |
| Ключи | PK(id)<br>FK(plan_id,plan_version) → market.plan_versions(id,version)<br>FK(order_line_id) → market.order_lines.id<br>UQ(order_line_id) |
| Индексы | (buyer_id,state,valid_until)<br>(valid_until,id) WHERE state=active |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Усиление прав по подписке ограничено определённым явно перечнем тарифных возможностей. |

## market.upload_sessions

Владелец — market/resources. Файл — `source/module/market/src/resources/uploads.rs`. Миграция — `source/database/migrations/0012_files.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>owner_id uuid<br>version_id uuid<br>expected_size bigint<br>expected_digest bytea?<br>storage_upload_id text?<br>state text<br>expires_at timestamptz |
| Ключи | PK(id)<br>FK(version_id) → market.versions.id |
| Индексы | (owner_id,state)<br>(expires_at,id) |
| Хранение | Предлагаемый предел 24 часа после истечения. Очистка без обращения к недоступному объекту в публичной выдаче. |
| Ограничения | Ограничение квоты учитывает незаконченные загрузки. |

## market.version_files

Владелец — market/resources. Файл — `source/module/market/src/resources/versions.rs`. Миграция — `source/database/migrations/0012_files.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | version_id uuid<br>file_id uuid<br>label text<br>position integer |
| Ключи | PK(version_id,file_id)<br>FK(version_id) → market.versions.id<br>FK(file_id) → market.file_objects.id |
| Индексы | (file_id,version_id)<br>(version_id,position) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | После одобрения связь неизменна. Новые файлы образуют новую редакцию версии. |

## market.version_releases

Владелец — market/resources. Файл — `source/module/market/src/resources/versions.rs`. Миграция — `source/database/migrations/0015_market_publication.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>version_id uuid<br>sequence bigint<br>snapshot jsonb<br>status text<br>published_at timestamptz?<br>revoked_at timestamptz?<br>risk_reason text? |
| Ключи | PK(id)<br>UQ(version_id,sequence)<br>FK(version_id) → market.versions.id |
| Индексы | (version_id,sequence DESC)<br>(published_at,id) WHERE status=scheduled |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Снимок содержит неизменяемые идентификаторы file_objects. Последнюю доступную версию определять в пределах канала. |

## market.versions

Владелец — market/resources. Файл — `source/module/market/src/resources/versions.rs`. Миграция — `source/database/migrations/0009_catalog.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>product_id uuid<br>version_label text<br>channel text<br>release_state text<br>release_at timestamptz?<br>compatibility jsonb<br>notes_md text<br>created_at timestamptz |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(product_id,version_label)<br>FK(product_id) → market.products.id |
| Индексы | (product_id,channel,release_at DESC,id DESC) WHERE release_state=available |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Канал ∈ {alpha,beta,rc,stable}<br>один одобренный набор файлов на редакцию. |

## money.accounts

Владелец — money/finance. Файл — `source/module/money/src/finance/ledger.rs`. Миграция — `source/database/migrations/0016_ledger.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>owner_kind text<br>owner_id uuid<br>currency char(3)<br>bucket text<br>origin text<br>normal_side text<br>allow_negative bool |
| Ключи | PK(id)<br>UQ(owner_kind,owner_id,currency,bucket,origin)<br>UQ(id,currency) |
| Индексы | (owner_kind,owner_id,currency) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Bucket и origin задаются предикатом доступности. Перевод из пополнения в доступную к выводу выручку запрещён без разрешённой бизнес-операции. |

## money.achievement_grants

Владелец — money/rewards. Файл — `source/module/money/src/rewards/awards.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>achievement_code text<br>rule_id uuid<br>season text<br>awarded_at timestamptz<br>revoked_at timestamptz? |
| Ключи | PK(id)<br>UQ(account_id,achievement_code,season) |
| Индексы | (account_id,awarded_at DESC) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Скрытый или отозванный значок исключается из публичной проекции. |

## money.balance_snapshots

Владелец — money/finance. Файл — `source/module/money/src/finance/ledger.rs`. Миграция — `source/database/migrations/0016_ledger.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>revision bigint<br>amount_minor bigint<br>last_journal_id uuid<br>updated_at timestamptz |
| Ключи | PK(account_id)<br>FK(account_id) → money.accounts.id<br>FK(last_journal_id) → money.journal.id |
| Индексы | По PK и UNIQUE |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Проекция обновляется с проводками и пересобирается по журналу. Проверка неотрицательного остатка по правилу счета. |

## money.journal

Владелец — money/finance. Файл — `source/module/money/src/finance/ledger.rs`. Миграция — `source/database/migrations/0016_ledger.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>currency char(3)<br>effect_kind text<br>effect_key text<br>length int<br>recorded_at timestamptz<br>reversal_of uuid? |
| Ключи | PK(id)<br>UQ(effect_kind,effect_key)<br>UQ(id,currency)<br>FK(reversal_of) → money.journal.id |
| Индексы | (recorded_at,id)<br>(reversal_of) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | length ≥ 2<br>проведённые операции запрещено менять. Частичные компенсации разрешены в пределах остатка оригинала. |

## money.payee_versions

Владелец — money/finance. Файл — `source/module/money/src/finance/payouts.rs`. Миграция — `source/database/migrations/0019_money_payments.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | payee_id uuid<br>version bigint<br>recipient_ref text<br>verification_state text<br>active_from timestamptz?<br>risk_until timestamptz?<br>changed_by uuid |
| Ключи | PK(payee_id,version) |
| Индексы | (payee_id,active_from DESC) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Хранить ссылку или токен провайдера вместо копии реквизитов где возможно. Изменение требует подтверждения и задержки по политике. |

## money.payment_attempts

Владелец — money/finance. Файл — `source/module/money/src/finance/payments.rs`. Миграция — `source/database/migrations/0019_money_payments.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>provider text<br>merchant_scope text<br>provider_ref text?<br>order_id uuid?<br>owner_id uuid<br>purpose text<br>amount_minor bigint<br>currency char(3)<br>intent_key text<br>state text<br>updated_at timestamptz |
| Ключи | PK(id)<br>UQ(intent_key)<br>UQ(provider,merchant_scope,provider_ref) |
| Индексы | (order_id,state)<br>(provider,state,updated_at) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Получатель и среда часть merchant_scope. Один и тот же intent_key не повторяется в другом контексте. |

## money.payouts

Владелец — money/finance. Файл — `source/module/money/src/finance/payouts.rs`. Миграция — `source/database/migrations/0019_money_payments.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>payee_id uuid<br>payee_version bigint<br>reserve_journal_id uuid<br>provider text<br>merchant_scope text<br>provider_ref text?<br>amount_minor bigint<br>currency char(3)<br>state text<br>request_key text<br>created_at timestamptz |
| Ключи | PK(id)<br>UQ(request_key)<br>UQ(provider,merchant_scope,provider_ref)<br>FK(payee_id,payee_version) → money.payee_versions(payee_id,version)<br>FK(reserve_journal_id) → money.journal.id |
| Индексы | (payee_id,created_at DESC,id)<br>(state,created_at,id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Реквизиты привязаны к редакции. После смены требуется повтор согласования до отправки, если это предполагает политика. |

## money.point_allocations

Владелец — money/rewards. Файл — `source/module/money/src/rewards/points.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | debit_id uuid<br>lot_id uuid<br>points bigint<br>cancelled_points bigint |
| Ключи | PK(debit_id,lot_id)<br>FK(debit_id) → money.point_entries.id<br>FK(lot_id) → money.point_lots.id |
| Индексы | (lot_id,debit_id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | points > 0<br>0 ≤ cancelled_points ≤ points. Возврат следует исходным лотам и политике окончания. |

## money.point_entries

Владелец — money/rewards. Файл — `source/module/money/src/rewards/points.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>source_type text<br>source_id uuid<br>effect_kind text<br>rule_id uuid<br>rule_version bigint<br>change_points bigint<br>original_id uuid?<br>created_at timestamptz<br>expires_at timestamptz? |
| Ключи | PK(id)<br>UQ(account_id,source_type,source_id,effect_kind,rule_id)<br>FK(rule_id,rule_version) → money.reward_rules(id,version)<br>FK(original_id) → money.point_entries.id |
| Индексы | (account_id,created_at,id)<br>(expires_at,id) WHERE expires_at IS NOT NULL |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Ненулевые записи, никогда не учитываются в RUB. Периодический пересчёт, отмена отдельной записью. |

## money.point_lots

Владелец — money/rewards. Файл — `source/module/money/src/rewards/points.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>grant_id uuid<br>remaining bigint<br>expires_at timestamptz? |
| Ключи | PK(id)<br>UQ(grant_id)<br>FK(grant_id) → money.point_entries.id |
| Индексы | (account_id,expires_at,id) WHERE remaining>0 |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | remaining ≥ 0. Списывать наиболее близкие к завершению лоты. Выборка под блокировкой владельца баланса. |

## money.postings

Владелец — money/finance. Файл — `source/module/money/src/finance/ledger.rs`. Миграция — `source/database/migrations/0016_ledger.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | journal_id uuid<br>seq int<br>account_id uuid<br>currency char(3)<br>side text<br>amount_minor bigint |
| Ключи | PK(journal_id,seq)<br>FK(journal_id,currency) → money.journal(id,currency)<br>FK(account_id,currency) → money.accounts(id,currency) |
| Индексы | (account_id,journal_id,seq) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | amount_minor > 0<br>side ∈ {debit,credit}. Сумма дебетов равна кредитам внутри транзакции. |

## money.provider_events

Владелец — money/finance. Файл — `source/module/money/src/finance/payments.rs`. Миграция — `source/database/migrations/0019_money_payments.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>provider text<br>merchant_scope text<br>external_event_id text<br>effect_kind text<br>external_operation_id text<br>payload_digest bytea<br>state text<br>received_at timestamptz<br>applied_at timestamptz? |
| Ключи | PK(id)<br>UQ(provider,merchant_scope,external_event_id) |
| Индексы | (provider,merchant_scope,effect_kind,external_operation_id)<br>(state,received_at,id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Хранить минимальное нормализованное событие. Сырые карточные данные не принимаются. |

## money.reconciliations

Владелец — money/finance. Файл — `source/module/money/src/finance/reconcile.rs`. Миграция — `source/database/migrations/0019_money_payments.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>provider text<br>merchant_scope text<br>period_start timestamptz<br>period_end timestamptz<br>external_row_key text<br>mismatch_kind text<br>state text<br>opaque_ref text<br>closed_by uuid? |
| Ключи | PK(id)<br>UQ(provider,merchant_scope,external_row_key,mismatch_kind) |
| Индексы | (state,period_start,id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Расхождение переводит связанную операцию в очередь сверки. Компенсация записывается отдельной операцией. |

## money.referral_awards

Владелец — money/rewards. Файл — `source/module/money/src/rewards/referrals.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>buyer_id uuid<br>referrer_id uuid<br>order_line_id uuid<br>reward_kind text<br>maturity_at timestamptz<br>state text<br>result_ref uuid? |
| Ключи | PK(id)<br>UQ(order_line_id,reward_kind) |
| Индексы | (state,maturity_at,id)<br>(referrer_id,state) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Награждение после окна риска. Событие возврата компенсирует<br>начисление деньгами только для верифицированных партнёров. |

## money.referral_bindings

Владелец — money/rewards. Файл — `source/module/money/src/rewards/referrals.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | referee_id uuid<br>referrer_id uuid<br>campaign_id uuid<br>bound_at timestamptz<br>expires_at timestamptz? |
| Ключи | PK(referee_id,campaign_id) |
| Индексы | (referrer_id,campaign_id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | referee_id ≠ referrer_id. Только одна прямая связь и проверка независимости получателей. |

## money.refunds

Владелец — money/finance. Файл — `source/module/money/src/finance/payments.rs`. Миграция — `source/database/migrations/0019_money_payments.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>attempt_id uuid<br>request_key text<br>provider_ref text?<br>amount_minor bigint<br>state text<br>expected_terms jsonb<br>created_at timestamptz |
| Ключи | PK(id)<br>UQ(request_key)<br>UQ(attempt_id,provider_ref)<br>FK(attempt_id) → money.payment_attempts.id |
| Индексы | (attempt_id,state)<br>(state,created_at,id) |
| Хранение | До конца применимого финансового срока и открытых споров. Срок и доступ утверждаются владельцем и профильным специалистом. |
| Ограничения | Сумма проведённых и ожидающих возвратов ≤ изначальной подтверждённой оплаты за вычетом неприменимых инструментов. |

## money.reward_rules

Владелец — money/rewards. Файл — `source/module/money/src/rewards/points.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>version bigint<br>rule_kind text<br>account_limit bigint?<br>budget_minor bigint?<br>config jsonb<br>active_from timestamptz<br>active_until timestamptz? |
| Ключи | PK(id,version) |
| Индексы | (rule_kind,active_from DESC) |
| Хранение | Сохранять использованные редакции по сроку связанных операций. Старые неиспользованные редакции можно архивировать. |
| Ограничения | Баллы и денежный бюджет программы имеют разные единицы. |

## money.xp_entries

Владелец — money/rewards. Файл — `source/module/money/src/rewards/xp.rs`. Миграция — `source/database/migrations/0020_money_rewards.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>source_kind text<br>source_key text<br>change_xp bigint<br>rule_id uuid<br>rule_version bigint<br>effective_at timestamptz |
| Ключи | PK(id)<br>UQ(account_id,source_kind,source_key,rule_id)<br>FK(rule_id,rule_version) → money.reward_rules(id,version) |
| Индексы | (account_id,effective_at DESC,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | XP не покупают и не переводят. Компенсация имеет самостоятельный источник. |

## ops.ad_campaigns

Владелец — operations.promotion. Файл — `source/module/operations/src/promotion/campaigns.rs`. Миграция — `source/database/migrations/0014_promotion_search.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>account_id uuid<br>subject_kind text<br>subject_id uuid<br>revision bigint<br>state text<br>asset_ref uuid<br>approved_rev bigint nullable<br>label_key text<br>placement text<br>game_key text nullable<br>category_key text nullable<br>from_at timestamptz<br>to_at timestamptz<br>rotation_weight int<br>max_per_window int<br>budget_ref uuid nullable |
| Ключи | PK(id)<br>UNIQUE(public_id)<br>FK(account_id) -> people.accounts.id<br>CHECK from_at < to_at<br>CHECK rotation_weight>0<br>CHECK max_per_window>=0 |
| Индексы | (placement,game_key,category_key,from_at,to_at) WHERE state=active |
| Хранение | финансовый срок отдельной политики |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.ad_impressions

Владелец — operations.promotion. Файл — `source/module/operations/src/promotion/campaigns.rs`. Миграция — `source/database/migrations/0014_promotion_search.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | campaign_id uuid<br>serve_id uuid<br>subject_tag bytea<br>bucket_start timestamptz<br>clicked_at timestamptz nullable<br>recorded_at timestamptz |
| Ключи | PK(campaign_id,serve_id)<br>FK(campaign_id) -> ops.ad_campaigns.id |
| Индексы | (campaign_id,subject_tag,bucket_start)<br>(recorded_at) |
| Хранение | 90 дней по умолчанию, уточнить политику |
| Ограничения | Отдельное агрегирование. Источник метки не даёт клиенту просмотреть учёт другого пользователя. |

## ops.admin_account_notes

Владелец — operations.administration. Файл — `source/module/operations/src/administration/mod.rs`. Миграция — `source/database/migrations/0008_administration.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>subject_id uuid<br>actor_id uuid<br>reason_id uuid<br>note_document jsonb<br>created_at timestamptz |
| Ключи | PK(id)<br>FK(subject_id,actor_id) -> people.accounts.id |
| Индексы | (subject_id,created_at DESC) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.admin_layouts

Владелец — operations.administration. Файл — `source/module/operations/src/administration/mod.rs`. Миграция — `source/database/migrations/0008_administration.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>layout_version int<br>widgets jsonb<br>updated_at timestamptz |
| Ключи | PK/FK(account_id) -> people.accounts.id |
| Индексы | По PK и UNIQUE |
| Хранение | до анонимизации аккаунта |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.analytics_daily

Владелец — operations.administration. Файл — `source/module/operations/src/administration/analytics.rs`. Миграция — `source/database/migrations/0008_administration.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | day date<br>scope_kind text<br>scope_key text<br>metric text<br>dimension_key text<br>value bigint<br>algorithm_version int<br>refreshed_at timestamptz |
| Ключи | PK(day,scope_kind,scope_key,metric,dimension_key)<br>CHECK algorithm_version>0 |
| Индексы | (scope_kind,scope_key,metric,day DESC) |
| Хранение | 12 месяцев по умолчанию, уточнить политику |
| Ограничения | Разрезы с малой выборкой не выдаются; агрегат пересчитывается, деньги не переоцениваются по счётчикам. |

## ops.api_clients

Владелец — operations.administration. Файл — `source/module/operations/src/administration/api.rs`. Миграция — `source/database/migrations/0008_administration.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>purpose text<br>environment text<br>status text<br>scope_set text[]<br>limits_profile text<br>version bigint<br>created_at timestamptz |
| Ключи | PK(id)<br>UNIQUE(public_id) |
| Индексы | (status,environment) |
| Хранение | до отзыва или окончания действия |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.api_credentials

Владелец — operations.administration. Файл — `source/module/operations/src/administration/api.rs`. Миграция — `source/database/migrations/0008_administration.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>client_id uuid<br>token_digest bytea<br>issued_at timestamptz<br>expires_at timestamptz<br>revoked_at timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(token_digest)<br>FK(client_id) -> ops.api_clients.id |
| Индексы | (client_id,expires_at) WHERE revoked_at IS NULL |
| Хранение | до истечения и 30 дней для расследований |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.appeals

Владелец — operations.moderation. Файл — `source/module/operations/src/moderation/sanctions.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>case_id uuid<br>requester_id uuid<br>closed_by uuid nullable<br>reason_document jsonb<br>state text<br>version bigint<br>opened_at timestamptz |
| Ключи | PK(id)<br>FK(case_id) -> ops.moderation_cases.id<br>FK(requester_id,closed_by) -> people.accounts.id<br>UNIQUE(case_id,requester_id) WHERE state=pending |
| Индексы | (state,opened_at) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.audit_log

Владелец — operations.administration. Файл — `source/module/operations/src/administration/audit.rs`. Миграция — `source/database/migrations/0004_audit.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>actor_account_id uuid nullable<br>actor_type text<br>acting_grant_id uuid nullable<br>action text<br>subject_kind text<br>subject_id uuid nullable<br>reason_code text<br>reason_id uuid nullable<br>revision bigint nullable<br>result text<br>request_id uuid<br>occurred_at timestamptz<br>metadata_safe jsonb |
| Ключи | PK(id)<br>FK(actor_account_id) -> people.accounts.id |
| Индексы | (subject_kind,subject_id,occurred_at DESC)<br>(actor_account_id,occurred_at DESC)<br>(occurred_at) |
| Хранение | по классу события, финансы и legal hold отдельно |
| Ограничения | Без текстов сообщений, секретов и закрытых payload. Реестр metadata_safe по action. Обслуживание срока отдельной ролью. |

## ops.disputes

Владелец — operations.support. Файл — `source/module/operations/src/support/disputes.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>ticket_id uuid<br>subject_kind text<br>subject_id uuid<br>state text<br>assigned_arbiter_id uuid nullable<br>decision_ref uuid nullable<br>version bigint<br>created_at timestamptz<br>decided_at timestamptz nullable |
| Ключи | PK(id)<br>FK(ticket_id) -> ops.tickets.id<br>FK(assigned_arbiter_id) -> people.accounts.id<br>UNIQUE(subject_kind,subject_id) WHERE state IN (open,review,appeal) |
| Индексы | (assigned_arbiter_id,state) |
| Хранение | финансовый срок отдельной политики |
| Ограничения | Денежный заказ резервируется либо решается транзакцией с market и money в server/flows. |

## ops.evidence_access

Владелец — operations.support. Файл — `source/module/operations/src/support/disputes.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>dispute_id uuid<br>actor_id uuid<br>evidence_kind text<br>evidence_id uuid<br>purpose text<br>expires_at timestamptz<br>revoked_at timestamptz nullable |
| Ключи | PK(id)<br>FK(dispute_id) -> ops.disputes.id<br>FK(actor_id) -> people.accounts.id |
| Индексы | (actor_id,dispute_id,expires_at) WHERE revoked_at IS NULL |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.moderation_cases

Владелец — operations.moderation. Файл — `source/module/operations/src/moderation/queue.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>report_id uuid nullable<br>subject_kind text<br>subject_id uuid<br>subject_revision bigint<br>state text<br>priority smallint<br>assigned_id uuid nullable<br>version bigint<br>received_at timestamptz<br>updated_at timestamptz |
| Ключи | PK(id)<br>FK(report_id) -> ops.reports.id<br>FK(assigned_id) -> people.accounts.id<br>UNIQUE(subject_kind,subject_id,subject_revision) WHERE state IN (queued,assigned,escalated) |
| Индексы | (priority DESC,received_at) WHERE state=queued<br>(assigned_id,updated_at DESC) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.moderation_decisions

Владелец — operations.moderation. Файл — `source/module/operations/src/moderation/queue.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>case_id uuid<br>by_account uuid<br>decision text<br>case_version bigint<br>reason_code text<br>note_safe text<br>created_at timestamptz |
| Ключи | PK(id)<br>UNIQUE(case_id,case_version)<br>FK(case_id) -> ops.moderation_cases.id<br>FK(by_account) -> people.accounts.id |
| Индексы | (case_id,created_at) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.notification_deliveries

Владелец — operations.notifications. Файл — `source/module/operations/src/notifications/delivery.rs`. Миграция — `source/database/migrations/0007_notifications.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>notification_id uuid<br>destination_id uuid<br>state text<br>attempt int<br>next_attempt_at timestamptz<br>lease_until timestamptz nullable<br>lease_generation bigint<br>safe_result text nullable<br>confirmed_at timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(notification_id,destination_id)<br>FK(notification_id) -> ops.notifications.id<br>FK(destination_id) -> ops.notification_destinations.id<br>CHECK attempt>=0 |
| Индексы | (state,next_attempt_at) WHERE state IN (queued,retry)<br>(lease_until) WHERE state=sending |
| Хранение | 90 дней по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.notification_destinations

Владелец — operations.notifications. Файл — `source/module/operations/src/notifications/preferences.rs`. Миграция — `source/database/migrations/0007_notifications.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>channel text<br>endpoint_digest bytea<br>endpoint_encrypted bytea<br>verified_at timestamptz<br>revoked_at timestamptz nullable |
| Ключи | PK(id)<br>FK(account_id) -> people.accounts.id<br>UNIQUE(account_id,channel,endpoint_digest) |
| Индексы | (account_id,channel) WHERE revoked_at IS NULL |
| Хранение | до отзыва или окончания действия |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.notification_preferences

Владелец — operations.notifications. Файл — `source/module/operations/src/notifications/preferences.rs`. Миграция — `source/database/migrations/0007_notifications.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>category text<br>channel text<br>enabled bool<br>locale text<br>updated_at timestamptz |
| Ключи | PK(account_id,category,channel)<br>FK(account_id) -> people.accounts.id |
| Индексы | По PK и UNIQUE |
| Хранение | до анонимизации аккаунта |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.notifications

Владелец — operations.notifications. Файл — `source/module/operations/src/notifications/mod.rs`. Миграция — `source/database/migrations/0007_notifications.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>source_event_id uuid<br>kind text<br>locale_key text<br>public_payload jsonb<br>created_at timestamptz<br>seen_at timestamptz nullable<br>read_at timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(account_id,source_event_id,kind)<br>FK(account_id) -> people.accounts.id |
| Индексы | (account_id,created_at DESC,id)<br>(account_id,created_at DESC) WHERE read_at IS NULL |
| Хранение | 90 дней по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.reports

Владелец — operations.moderation. Файл — `source/module/operations/src/moderation/queue.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>reporter_id uuid nullable<br>subject_kind text<br>subject_id uuid<br>subject_revision bigint nullable<br>category text<br>note_document jsonb<br>created_at timestamptz |
| Ключи | PK(id)<br>FK(reporter_id) -> people.accounts.id |
| Индексы | (subject_kind,subject_id,created_at DESC) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.sanctions

Владелец — operations.moderation. Файл — `source/module/operations/src/moderation/sanctions.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>case_id uuid<br>action_key text<br>scope_kind text<br>scope_id uuid nullable<br>starts_at timestamptz<br>ends_at timestamptz nullable<br>lifted_at timestamptz nullable<br>reason_code text |
| Ключи | PK(id)<br>FK(account_id) -> people.accounts.id<br>FK(case_id) -> ops.moderation_cases.id<br>CHECK starts_at < ends_at при наличии |
| Индексы | (account_id,action_key,ends_at) WHERE lifted_at IS NULL |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.search_documents

Владелец — operations.search. Файл — `source/module/operations/src/search/mod.rs`. Миграция — `source/database/migrations/0014_promotion_search.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | kind text<br>subject_id uuid<br>projection_version bigint<br>locale text<br>game_key text nullable<br>category_key text nullable<br>title_public text<br>snippet_source text<br>lexemes tsvector<br>public_flag bool<br>updated_at timestamptz |
| Ключи | PK(kind,subject_id,locale)<br>CHECK projection_version>0 |
| Индексы | GIN(lexemes) WHERE public_flag<br>GIN(title_public gin_trgm_ops) WHERE public_flag<br>(game_key,category_key,updated_at DESC) WHERE public_flag |
| Хранение | удалить/обнулить при отзыве видимости |
| Ограничения | Tombstone сохраняет последнее число ревизии без текста до завершения воспроизведения очереди. Закрытые результаты через владельца ресурса. |

## ops.search_history

Владелец — operations.search. Файл — `source/module/operations/src/search/query.rs`. Миграция — `source/database/migrations/0014_promotion_search.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>term text<br>used_at timestamptz<br>filter_safe jsonb |
| Ключи | PK(account_id,used_at,term)<br>FK(account_id) -> people.accounts.id |
| Индексы | (account_id,used_at DESC)<br>(used_at) |
| Хранение | 30 дней и пользовательская очистка |
| Ограничения | Отключено по запросу, отдельно от списка подсказок для гостей. |

## ops.setting_revisions

Владелец — operations.administration. Файл — `source/module/operations/src/administration/settings.rs`. Миграция — `source/database/migrations/0008_administration.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>scope_key text<br>revision bigint<br>parent_revision bigint nullable<br>state text<br>patch_validated jsonb<br>by_account uuid<br>reason_code text<br>scheduled_at timestamptz nullable<br>activated_at timestamptz nullable<br>created_at timestamptz |
| Ключи | PK(id)<br>UNIQUE(scope_key,revision)<br>FK(by_account) -> people.accounts.id<br>UNIQUE(scope_key) WHERE state=active |
| Индексы | (scheduled_at) WHERE state=scheduled |
| Хранение | 12 месяцев по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.settings_rollout

Владелец — operations.administration. Файл — `source/module/operations/src/administration/settings.rs`. Миграция — `source/database/migrations/0008_administration.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | revision_id uuid<br>process_instance_id uuid<br>state text<br>checked_at timestamptz<br>safe_error_code text nullable |
| Ключи | PK(revision_id,process_instance_id)<br>FK(revision_id) -> ops.setting_revisions.id |
| Индексы | (checked_at) |
| Хранение | 90 дней по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.ticket_attachments

Владелец — operations.support. Файл — `source/module/operations/src/support/tickets.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | ticket_entry_id uuid<br>object_id uuid<br>file_state text |
| Ключи | PK(ticket_entry_id,object_id)<br>FK(ticket_entry_id) -> ops.ticket_entries.id |
| Индексы | (object_id) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Проверка хранилищем и областью обращения. Публичный GET файла отсутствует. |

## ops.ticket_entries

Владелец — operations.support. Файл — `source/module/operations/src/support/tickets.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>ticket_id uuid<br>actor_id uuid nullable<br>kind text<br>audience text<br>body_document jsonb<br>created_at timestamptz |
| Ключи | PK(id)<br>FK(ticket_id) -> ops.tickets.id<br>FK(actor_id) -> people.accounts.id<br>CHECK audience participants/staff |
| Индексы | (ticket_id,created_at,id) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.ticket_guest_access

Владелец — operations.support. Файл — `source/module/operations/src/support/tickets.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | ticket_id uuid<br>digest bytea<br>expires_at timestamptz<br>revoked_at timestamptz nullable |
| Ключи | PK(ticket_id,digest)<br>UNIQUE(digest)<br>FK(ticket_id) -> ops.tickets.id |
| Индексы | (expires_at) |
| Хранение | 90 дней по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.ticket_targets

Владелец — operations.support. Файл — `source/module/operations/src/support/tickets.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | ticket_id uuid<br>subject_kind text<br>subject_id uuid |
| Ключи | PK(ticket_id,subject_kind,subject_id)<br>FK(ticket_id) -> ops.tickets.id |
| Индексы | (subject_kind,subject_id) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## ops.tickets

Владелец — operations.support. Файл — `source/module/operations/src/support/tickets.rs`. Миграция — `source/database/migrations/0013_support_moderation.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>account_id uuid nullable<br>form_kind text<br>priority smallint<br>state text<br>assignee_id uuid nullable<br>due_at timestamptz nullable<br>merged_into uuid nullable<br>version bigint<br>rating smallint nullable<br>created_at timestamptz<br>updated_at timestamptz |
| Ключи | PK(id)<br>UNIQUE(public_id)<br>FK(account_id,assignee_id) -> people.accounts.id<br>FK(merged_into) -> ops.tickets.id<br>CHECK rating 1..5 |
| Индексы | (assignee_id,state,due_at)<br>(account_id,updated_at DESC) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.accounts

Владелец — people.identity. Файл — `source/module/people/src/identity/storage.rs`. Миграция — `source/database/migrations/0001_identity.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>email_norm text<br>email_delivery text<br>password_phc text nullable<br>status text<br>email_verified_at timestamptz nullable<br>auth_epoch bigint<br>created_at timestamptz<br>updated_at timestamptz<br>delete_after timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(public_id)<br>UNIQUE(email_norm) WHERE status <> erased<br>CHECK enum status |
| Индексы | (delete_after) WHERE status = pending_delete |
| Хранение | до анонимизации аккаунта |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.auth_attempts

Владелец — people.identity. Файл — `source/module/people/src/identity/login.rs`. Миграция — `source/database/migrations/0001_identity.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid nullable<br>outcome text<br>network_tag bytea nullable<br>device_label text nullable<br>happened_at timestamptz |
| Ключи | PK(id)<br>FK(account_id) -> people.accounts.id ON DELETE SET NULL |
| Индексы | (account_id,happened_at DESC)<br>(happened_at) |
| Хранение | 90 дней по умолчанию, уточнить политику |
| Ограничения | Неудачная попытка с неизвестным аккаунтом не хранит исходный логин. |

## people.authenticators

Владелец — people.identity. Файл — `source/module/people/src/identity/mfa.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>kind text<br>credential_id bytea nullable<br>public_key bytea nullable<br>totp_encrypted bytea nullable<br>sign_count bigint<br>name text<br>created_at timestamptz<br>revoked_at timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(credential_id)<br>FK(account_id) -> people.accounts.id<br>CHECK kind webauthn/totp |
| Индексы | (account_id) WHERE revoked_at IS NULL |
| Хранение | до отзыва или окончания действия |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.capability_grants

Владелец — people.access. Файл — `source/module/people/src/access/grants.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>capability text<br>scope_kind text<br>scope_id uuid nullable<br>effect text<br>starts_at timestamptz<br>ends_at timestamptz nullable<br>revoked_at timestamptz nullable<br>issued_by uuid<br>reason text |
| Ключи | PK(id)<br>FK(account_id,issued_by) -> people.accounts.id<br>CHECK effect allow/deny |
| Индексы | (account_id,capability,scope_kind,scope_id) WHERE revoked_at IS NULL<br>(ends_at) |
| Хранение | 12 месяцев по умолчанию, уточнить политику |
| Ограничения | В рамках применимой политики явный deny приоритетнее allow. Роль делегата не может менять своего издателя. |

## people.challenges

Владелец — people.identity. Файл — `source/module/people/src/identity/recovery.rs`. Миграция — `source/database/migrations/0001_identity.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>purpose text<br>digest bytea<br>bound_session_id uuid nullable<br>private_payload jsonb<br>expires_at timestamptz<br>used_at timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(digest)<br>FK(account_id) -> people.accounts.id<br>FK(bound_session_id) -> people.sessions.id |
| Индексы | (expires_at)<br>(account_id,purpose,used_at) |
| Хранение | до истечения и 30 дней для расследований |
| Ограничения | Закрытая полезная нагрузка только для потребителя; данные подтверждения почты и факторов исключены из логов. |

## people.external_identities

Владелец — people.identity. Файл — `source/module/people/src/identity/discord.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>provider text<br>external_subject text<br>attached_at timestamptz<br>revoked_at timestamptz nullable |
| Ключи | PK(account_id,provider)<br>FK(account_id) -> people.accounts.id<br>UNIQUE(provider,external_subject) WHERE revoked_at IS NULL |
| Индексы | По PK и UNIQUE |
| Хранение | до отзыва или окончания действия |
| Ограничения | Токен обмена OAuth обрабатывается в памяти; web push и другие способные отправлять назначения изолированы. |

## people.oauth_link_attempts

Владелец — people.identity. Файл — `source/module/people/src/identity/discord.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>session_id uuid<br>state_digest bytea<br>pkce_verifier_encrypted bytea<br>expires_at timestamptz<br>used_at timestamptz nullable<br>candidate_subject text nullable<br>callback_accepted_at timestamptz nullable<br>link_confirmed_at timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(state_digest)<br>FK(account_id) -> people.accounts.id<br>FK(session_id) -> people.sessions.id |
| Индексы | (expires_at) |
| Хранение | 15 минут; после истечения удалить секрет |
| Ограничения |  Callback заполняет черновик, удаляет verifier. POST подтверждения одноразово связывает внешний subject с текущим аккаунтом. |

## people.organization_members

Владелец — people.organizations. Файл — `source/module/people/src/organizations/mod.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | organization_id uuid<br>account_id uuid<br>membership_role text<br>profile_visibility bool<br>joined_at timestamptz<br>left_at timestamptz nullable |
| Ключи | PK(organization_id,account_id)<br>FK(organization_id) -> people.organizations.id<br>FK(account_id) -> people.accounts.id |
| Индексы | (account_id) WHERE left_at IS NULL |
| Хранение | срок членства и аудит после ухода |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.organization_requests

Владелец — people.organizations. Файл — `source/module/people/src/organizations/mod.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>organization_id uuid<br>account_id uuid<br>kind text<br>state text<br>expires_at timestamptz<br>reason text<br>created_at timestamptz |
| Ключи | PK(id)<br>FK(organization_id) -> people.organizations.id<br>FK(account_id) -> people.accounts.id<br>UNIQUE(organization_id,account_id,kind) WHERE state=pending |
| Индексы | (expires_at) WHERE state=pending |
| Хранение | 90 дней по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.organization_transfers

Владелец — people.organizations. Файл — `source/module/people/src/organizations/mod.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>organization_id uuid<br>from_account uuid<br>to_account uuid<br>state text<br>expires_at timestamptz |
| Ключи | PK(id)<br>FK(organization_id) -> people.organizations.id<br>FK(from_account,to_account) -> people.accounts.id<br>UNIQUE(organization_id) WHERE state=pending |
| Индексы | (expires_at) WHERE state=pending |
| Хранение | 12 месяцев по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.organizations

Владелец — people.organizations. Файл — `source/module/people/src/organizations/mod.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>slug text<br>name text<br>visibility text<br>status text<br>profile_document jsonb<br>version bigint<br>created_at timestamptz |
| Ключи | PK(id)<br>UNIQUE(public_id)<br>UNIQUE(slug)<br>CHECK version>0 |
| Индексы | (visibility,status,created_at) |
| Хранение | до архивирования; UUID для обязательств сохраняется |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.owner_transfers

Владелец — people.access. Файл — `source/module/people/src/access/owner.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>source_owner uuid<br>target_account uuid<br>expires_at timestamptz<br>accepted_at timestamptz nullable<br>cancelled_at timestamptz nullable |
| Ключи | PK(id)<br>FK(source_owner) -> people.platform_owners.id<br>FK(target_account) -> people.accounts.id |
| Индексы | (expires_at) |
| Хранение | 12 месяцев по умолчанию, уточнить политику |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.platform_owners

Владелец — people.access. Файл — `source/module/people/src/access/owner.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>activated_at timestamptz<br>revoked_at timestamptz nullable<br>activated_by uuid nullable |
| Ключи | PK(id)<br>FK(account_id,activated_by) -> people.accounts.id<br>UNIQUE(account_id) WHERE revoked_at IS NULL |
| Индексы | (revoked_at) |
| Хранение | 12 месяцев по умолчанию, уточнить политику |
| Ограничения | Правило последнего владельца обеспечивается операциями под блокировкой общего состояния. Прямой DML ограничен. |

## people.policy_versions

Владелец — people.access. Файл — `source/module/people/src/access/policy.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | scope_key text<br>epoch bigint<br>updated_at timestamptz |
| Ключи | PK(scope_key)<br>CHECK epoch>=0 |
| Индексы | По PK и UNIQUE |
| Хранение | до отзыва или окончания действия |
| Ограничения | Изменения совместно с отзывом. Общая версия реестра меняется при изменении наследуемых capabilities. |

## people.preferences

Владелец — people.identity. Файл — `source/module/people/src/identity/preferences.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>appearance jsonb<br>locale text<br>timezone text<br>visibility jsonb<br>message_policy text<br>motion bool<br>version bigint<br>updated_at timestamptz |
| Ключи | PK/FK(account_id) -> people.accounts.id<br>CHECK version>0 |
| Индексы | По PK и UNIQUE |
| Хранение | до анонимизации аккаунта |
| Ограничения | JSONB валидируется типизированной схемой. Фильтры и личные назначения исключены из публичного профиля. |

## people.profiles

Владелец — people.identity. Файл — `source/module/people/src/identity/profile.rs`. Миграция — `source/database/migrations/0001_identity.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>display_name text<br>headline text<br>bio_document jsonb<br>avatar_id uuid nullable<br>banner_id uuid nullable<br>portfolio_document jsonb<br>links jsonb<br>storefront_layout jsonb<br>version bigint<br>updated_at timestamptz |
| Ключи | PK/FK(account_id) -> people.accounts.id<br>CHECK version>0 |
| Индексы | По PK и UNIQUE |
| Хранение | до анонимизации аккаунта |
| Ограничения | Витрина, рейтинг и награды читаются через публичные проекции других доменов. |

## people.recovery_codes

Владелец — people.identity. Файл — `source/module/people/src/identity/mfa.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>digest bytea<br>batch_id uuid<br>expires_at timestamptz<br>used_at timestamptz nullable |
| Ключи | PK(account_id,digest)<br>FK(account_id) -> people.accounts.id |
| Индексы | (expires_at) |
| Хранение | до истечения и 30 дней для расследований |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.relationships

Владелец — people.identity. Файл — `source/module/people/src/identity/relationships.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | from_account uuid<br>to_account uuid<br>kind text<br>state text<br>updated_at timestamptz |
| Ключи | PK(from_account,to_account,kind)<br>FK обоих -> people.accounts.id<br>CHECK from_account<>to_account<br>CHECK kind follow/friend/block |
| Индексы | (to_account,kind,state) |
| Хранение | до отзыва или анонимизации |
| Ограничения | Дружба хранится на нормализованной паре; инициатор хранится в событии, обратное направление не создаёт дубль. |

## people.role_capabilities

Владелец — people.access. Файл — `source/module/people/src/access/grants.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | role_id uuid<br>capability text<br>delegable bool |
| Ключи | PK(role_id,capability)<br>FK(role_id) -> people.roles.id |
| Индексы | По PK и UNIQUE |
| Хранение | до отзыва или окончания действия |
| Ограничения | Capability из версионируемого реестра релиза. При неизвестном значении запись не применяют. |

## people.role_grants

Владелец — people.access. Файл — `source/module/people/src/access/grants.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>role_id uuid<br>scope_kind text<br>scope_id uuid nullable<br>starts_at timestamptz<br>ends_at timestamptz nullable<br>revoked_at timestamptz nullable<br>issued_by uuid<br>reason text |
| Ключи | PK(id)<br>FK(account_id,issued_by) -> people.accounts.id<br>FK(role_id) -> people.roles.id<br>CHECK starts_at < ends_at при наличии |
| Индексы | (account_id,role_id,scope_kind,scope_id) WHERE revoked_at IS NULL<br>(ends_at) |
| Хранение | 12 месяцев по умолчанию, уточнить политику |
| Ограничения | scope_id типизируется scope_kind, проверяется владельцем ресурса. Платформа имеет scope_id NULL. Операция выдачи блокирует соответствующую пару роли и области. |

## people.role_parents

Владелец — people.access. Файл — `source/module/people/src/access/grants.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | role_id uuid<br>parent_id uuid |
| Ключи | PK(role_id,parent_id)<br>FK обоих -> people.roles.id<br>CHECK role_id<>parent_id |
| Индексы | (parent_id) |
| Хранение | до отзыва или окончания действия |
| Ограничения | Обновление графа под транзакционной блокировкой реестра. После изменения — проверка DAG и новая версия. |

## people.roles

Владелец — people.access. Файл — `source/module/people/src/access/grants.rs`. Миграция — `source/database/migrations/0005_people_access.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>key text<br>version bigint<br>description text<br>builtin bool<br>updated_at timestamptz |
| Ключи | PK(id)<br>UNIQUE(key) |
| Индексы | По PK и UNIQUE |
| Хранение | до отзыва или окончания действия |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.sessions

Владелец — people.identity. Файл — `source/module/people/src/identity/session.rs`. Миграция — `source/database/migrations/0001_identity.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid<br>subject_hash bytea<br>kind text<br>auth_epoch bigint<br>parent_id uuid nullable<br>device_id uuid nullable<br>issued_at timestamptz<br>idle_until timestamptz<br>absolute_until timestamptz<br>last_reauth timestamptz nullable<br>revoked_at timestamptz nullable |
| Ключи | PK(id)<br>UNIQUE(subject_hash)<br>FK(account_id) -> people.accounts.id<br>FK(parent_id) -> people.sessions.id<br>CHECK kind web/admin |
| Индексы | (account_id,revoked_at)<br>(absolute_until) |
| Хранение | до истечения и 30 дней для расследований |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## people.usernames

Владелец — people.identity. Файл — `source/module/people/src/identity/storage.rs`. Миграция — `source/database/migrations/0001_identity.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | key text<br>account_id uuid<br>kind text<br>created_at timestamptz |
| Ключи | PK(key)<br>FK(account_id) -> people.accounts.id<br>UNIQUE(account_id) WHERE kind=current<br>CHECK kind current/alias/reserved |
| Индексы | (account_id,kind) |
| Хранение | до анонимизации аккаунта |
| Ограничения | При удалении прежние URL дают 404/410 по политике и не переназначаются в другой аккаунт, состояние reserved хранит минимум. |

## people.verifications

Владелец — people.identity. Файл — `source/module/people/src/identity/verification.rs`. Миграция — `source/database/migrations/0006_people_profile.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>account_id uuid nullable<br>organization_id uuid nullable<br>kind text<br>decision text<br>decision_by uuid<br>public_visible bool<br>reason_ref uuid nullable<br>expires_at timestamptz nullable<br>created_at timestamptz |
| Ключи | PK(id)<br>FK(account_id,decision_by) -> people.accounts.id<br>FK(organization_id) -> people.organizations.id<br>CHECK ровно один subject |
| Индексы | (account_id,kind,created_at DESC)<br>(organization_id,kind,created_at DESC) |
| Хранение | срок дела, затем 12 месяцев, legal hold отдельно |
| Ограничения | Применить ограничения ключей и проверку владельцем операции |

## social.activity_items

Владелец — social/events. Файл — `source/module/social/src/events/mod.rs`. Миграция — `source/database/migrations/0025_social_events.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>person_id uuid<br>action_code text<br>target_kind text<br>target_id uuid<br>visibility text<br>created_at timestamptz |
| Ключи | PK(id)<br>UQ(person_id,action_code,target_kind,target_id,id) |
| Индексы | (person_id,visibility,created_at DESC,id) |
| Хранение | Предлагаемый предел 90 дней для связанных с участником событий. Агрегаты хранятся отдельно. |
| Ограничения | Отложенная проекция. При чтении повторно проверить право на target. |

## social.boards

Владелец — social/community. Файл — `source/module/social/src/community/forum.rs`. Миграция — `source/database/migrations/0021_social_community.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>parent_id uuid?<br>game_id uuid?<br>slug text<br>title text<br>permission_code text<br>state text<br>position int |
| Ключи | PK(id)<br>UQ(slug)<br>FK(parent_id) → social.boards.id |
| Индексы | (parent_id,position,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Циклы дерева проверяются транзакционно. FK board_id в threads добавляется этой миграцией. |

## social.contest_entries

Владелец — social/events. Файл — `source/module/social/src/events/contests.rs`. Миграция — `source/database/migrations/0025_social_events.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>event_id uuid<br>proposer_id uuid<br>title text<br>artifact_ref uuid<br>state text<br>submitted_at timestamptz |
| Ключи | PK(id)<br>UQ(event_id,proposer_id,artifact_ref)<br>FK(event_id) → social.events.id |
| Индексы | (event_id,state,submitted_at,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Предмет заявки публикуется только с разрешённым объектом и после модерации. |

## social.contest_votes

Владелец — social/events. Файл — `source/module/social/src/events/contests.rs`. Миграция — `source/database/migrations/0025_social_events.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | event_id uuid<br>entry_id uuid<br>voter_id uuid<br>mode text<br>score smallint<br>recorded_at timestamptz |
| Ключи | PK(event_id,entry_id,voter_id,mode)<br>FK(entry_id) → social.contest_entries.id |
| Индексы | (event_id,mode,entry_id)<br>(event_id,voter_id,mode) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Запрет голоса за собственную работу и лимит на событие. entry принадлежит event. |

## social.conversation_members

Владелец — social/messaging. Файл — `source/module/social/src/messaging/membership.rs`. Миграция — `source/database/migrations/0023_social_messaging.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | conversation_id uuid<br>account_id uuid<br>membership_version bigint<br>role text<br>last_read_seq bigint<br>last_delivered_seq bigint<br>settings jsonb<br>joined_at timestamptz<br>revoked_at timestamptz? |
| Ключи | PK(conversation_id,account_id,joined_at)<br>FK(conversation_id) → social.conversations.id |
| Индексы | UQ(conversation_id,account_id) WHERE revoked_at IS NULL<br>(account_id,joined_at DESC) WHERE revoked_at IS NULL |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Курсоры монотонны и ограничены последним доступным номером. Повторное вступление не восстанавливает историю по умолчанию. |

## social.conversation_requests

Владелец — social/messaging. Файл — `source/module/social/src/messaging/membership.rs`. Миграция — `source/database/migrations/0023_social_messaging.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>sender_id uuid<br>recipient_id uuid<br>state text<br>resolved_at timestamptz?<br>expires_at timestamptz |
| Ключи | PK(id) |
| Индексы | UQ(sender_id,recipient_id) WHERE state=pending<br>(recipient_id,state,expires_at) |
| Хранение | Предлагаемый предел 30 дней после утраты актуальности. Исключить открытые споры и расследования. |
| Ограничения | Block блокирует запросы и повторное начало переписки. Риск обрабатывается без раскрытия причины третьим лицам. |

## social.conversations

Владелец — social/messaging. Файл — `source/module/social/src/messaging/messages.rs`. Миграция — `source/database/migrations/0023_social_messaging.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>kind text<br>context_id uuid?<br>latest_seq bigint<br>created_at timestamptz<br>state text |
| Ключи | PK(id)<br>UQ(public_id) |
| Индексы | (kind,context_id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Сообщения команды или сделки наследуют границу доступа и политику хранения своего контекста. |

## social.event_awards

Владелец — social/events. Файл — `source/module/social/src/events/contests.rs`. Миграция — `source/database/migrations/0025_social_events.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | event_id uuid<br>rank smallint<br>beneficiary_id uuid<br>award_kind text<br>award_ref uuid<br>state text |
| Ключи | PK(event_id,rank,award_kind)<br>FK(event_id) → social.events.id |
| Индексы | (beneficiary_id,event_id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Определённые результаты фиксируются редакцией. Событие награждения доставляется с устойчивым ключом. |

## social.events

Владелец — social/events. Файл — `source/module/social/src/events/contests.rs`. Миграция — `source/database/migrations/0025_social_events.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>scope_kind text<br>scope_id uuid?<br>slug text<br>title text<br>rules_version bigint<br>rules jsonb<br>status text<br>starts_at timestamptz<br>ends_at timestamptz |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(slug) |
| Индексы | (status,starts_at,id)<br>(scope_kind,scope_id,starts_at) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | ends_at > starts_at. После начала изменения по согласованной редакции с историей. |

## social.feed_signals

Владелец — social/publishing. Файл — `source/module/social/src/publishing/feed.rs`. Миграция — `source/database/migrations/0022_social_publishing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>event_id uuid<br>signal_kind text<br>subject_id uuid<br>weight numeric<br>occurred_at timestamptz |
| Ключи | PK(account_id,event_id,signal_kind) |
| Индексы | (account_id,occurred_at DESC,event_id) |
| Хранение | Предлагаемый предел 90 дней для связанных с участником событий. Агрегаты хранятся отдельно. |
| Ограничения | Пользователь отключает персонализацию. С запрещённым субъектом сигнал не выдаётся в ленту. |

## social.game_projects

Владелец — social/servers. Файл — `source/module/social/src/servers/verification.rs`. Миграция — `source/database/migrations/0024_social_projects.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>game_code text<br>organization_id uuid<br>slug text<br>name text<br>profile jsonb<br>verification_state text<br>state text |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(game_code,slug) |
| Индексы | (organization_id,state)<br>(game_code,state,slug) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Владелец и его команда проверены перед публикацией. Опрос на первом релизе отсутствует. |

## social.message_assets

Владелец — social/messaging. Файл — `source/module/social/src/messaging/messages.rs`. Миграция — `source/database/migrations/0023_social_messaging.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | conversation_id uuid<br>seq bigint<br>asset_ref uuid<br>position int |
| Ключи | PK(conversation_id,seq,asset_ref)<br>FK(conversation_id,seq) → social.messages(conversation_id,seq) |
| Индексы | (asset_ref) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Загрузка, предпросмотр и выдача проверяют принадлежность текущему диалогу, безопасность и статус. |

## social.message_changes

Владелец — social/messaging. Файл — `source/module/social/src/messaging/messages.rs`. Миграция — `source/database/migrations/0023_social_messaging.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | conversation_id uuid<br>seq bigint<br>revision_no bigint<br>modified_by uuid<br>change_kind text<br>body_md text?<br>changed_at timestamptz |
| Ключи | PK(conversation_id,seq,revision_no)<br>FK(conversation_id,seq) → social.messages(conversation_id,seq) |
| Индексы | (conversation_id,changed_at,seq) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Чтение ограничено правами диалога и основаниями просмотра изменений. |

## social.messages

Владелец — social/messaging. Файл — `source/module/social/src/messaging/messages.rs`. Миграция — `source/database/migrations/0023_social_messaging.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | conversation_id uuid<br>seq bigint<br>public_id uuid<br>sender_id uuid<br>client_ref uuid<br>reply_to_seq bigint?<br>body_md text<br>revision_no bigint<br>state text<br>sent_at timestamptz |
| Ключи | PK(conversation_id,seq)<br>UQ(public_id)<br>UQ(conversation_id,sender_id,client_ref)<br>FK(conversation_id) → social.conversations.id<br>FK(conversation_id,reply_to_seq) → social.messages(conversation_id,seq) |
| Индексы | (sender_id,sent_at DESC)<br>(conversation_id,seq DESC) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Порядок гарантируется внутри диалога. client_ref предотвращает повторы после переподключения. |

## social.poll_votes

Владелец — social/community. Файл — `source/module/social/src/community/forum.rs`. Миграция — `source/database/migrations/0021_social_community.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | poll_id uuid<br>account_id uuid<br>selected jsonb<br>voted_at timestamptz |
| Ключи | PK(poll_id,account_id)<br>FK(poll_id) → social.polls.id |
| Индексы | (poll_id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Количество вариантов и выбор из options проверяются под блокировкой опроса. |

## social.polls

Владелец — social/community. Файл — `source/module/social/src/community/forum.rs`. Миграция — `source/database/migrations/0021_social_community.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>thread_id uuid<br>question text<br>options jsonb<br>closes_at timestamptz<br>mode text |
| Ключи | PK(id)<br>FK(thread_id) → social.threads.id |
| Индексы | (thread_id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | После первого голоса ключи и семантика ответов неизменны. |

## social.project_reviews

Владелец — social/servers. Файл — `source/module/social/src/servers/verification.rs`. Миграция — `source/database/migrations/0024_social_projects.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>project_id uuid<br>reviewer_id uuid<br>proof_public_id uuid<br>score smallint<br>body_md text<br>state text<br>submitted_at timestamptz |
| Ключи | PK(id)<br>UQ(project_id,reviewer_id)<br>UQ(proof_public_id)<br>FK(project_id) → social.game_projects.id |
| Индексы | (project_id,state,submitted_at DESC,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Отзыв хранит признак и ссылку аудита подтверждения. Секрет может быть удалён по короткому сроку. |

## social.project_servers

Владелец — social/servers. Файл — `source/module/social/src/servers/mod.rs`. Миграция — `source/database/migrations/0024_social_projects.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>project_id uuid<br>label text<br>connect_address text<br>state text |
| Ключи | PK(id)<br>UQ(public_id)<br>FK(project_id) → social.game_projects.id |
| Индексы | (project_id,state,id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Описательный адрес подключения не используется как произвольный URL для фонового запроса. |

## social.publication_revisions

Владелец — social/publishing. Файл — `source/module/social/src/publishing/mod.rs`. Миграция — `source/database/migrations/0022_social_publishing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | publication_id uuid<br>revision_no bigint<br>locale text<br>title text<br>body_blocks jsonb<br>updated_at timestamptz<br>edited_by uuid<br>moderation_state text |
| Ключи | PK(publication_id,revision_no,locale)<br>FK(publication_id) → social.publications.id |
| Индексы | (moderation_state,updated_at,publication_id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Версии после публикации неизменяемы. Редакция с переводами становится публичной после одобрения. |

## social.publications

Владелец — social/publishing. Файл — `source/module/social/src/publishing/feed.rs`. Миграция — `source/database/migrations/0022_social_publishing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>author_id uuid<br>owner_context jsonb<br>kind text<br>slug text<br>state text<br>public_revision bigint?<br>published_at timestamptz? |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(slug) |
| Индексы | (kind,published_at DESC,id) WHERE state=published<br>(author_id,published_at DESC) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Видимость зависит от контекста и редакции. Группа, игра и проект проверяются владельцами. |

## social.reactions

Владелец — social/community. Файл — `source/module/social/src/community/discussions.rs`. Миграция — `source/database/migrations/0010_discussions.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | target_kind text<br>target_id uuid<br>account_id uuid<br>reaction text<br>created_at timestamptz |
| Ключи | PK(target_kind,target_id,account_id,reaction) |
| Индексы | (target_kind,target_id,reaction) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Сначала проверить видимость объекта. Межконтекстная ссылка обслуживается владельцем. |

## social.relationships

Владелец — social/community. Файл — `source/module/social/src/community/relationships.rs`. Миграция — `source/database/migrations/0021_social_community.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | from_id uuid<br>to_id uuid<br>kind text<br>state text<br>created_at timestamptz |
| Ключи | PK(from_id,to_id,kind) |
| Индексы | (to_id,kind,state,from_id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Пара друзей хранится канонически, двусторонняя операция атомарна. Block направлен, проверяется в обе стороны для диалогов. |

## social.replies

Владелец — social/community. Файл — `source/module/social/src/community/discussions.rs`. Миграция — `source/database/migrations/0010_discussions.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>thread_id uuid<br>parent_id uuid?<br>author_id uuid<br>body_md text<br>state text<br>posted_at timestamptz<br>revision_no bigint |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(thread_id,id)<br>FK(thread_id) → social.threads.id<br>FK(thread_id,parent_id) → social.replies(thread_id,id) |
| Индексы | (thread_id,posted_at,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Родитель строго в том же треде. Ссылка answer_id вводится после создания replies и проверяет thread_id. |

## social.reply_revisions

Владелец — social/community. Файл — `source/module/social/src/community/discussions.rs`. Миграция — `source/database/migrations/0010_discussions.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | reply_id uuid<br>revision_no bigint<br>author_id uuid<br>body_md text<br>edited_at timestamptz<br>reason_code text? |
| Ключи | PK(reply_id,revision_no)<br>FK(reply_id) → social.replies.id |
| Индексы | По PK и UNIQUE |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | История чтения ограничена правилами редактирования и модерации. |

## social.reputation_entries

Владелец — social/events. Файл — `source/module/social/src/events/reputation.rs`. Миграция — `source/database/migrations/0025_social_events.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | account_id uuid<br>source_type text<br>source_id uuid<br>rule_version bigint<br>adjustment bigint<br>created_at timestamptz |
| Ключи | PK(account_id,source_type,source_id,rule_version) |
| Индексы | (account_id,created_at DESC) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Репутация отдельно от XP и прав. Антинакрутка ограничивает повторный вклад от связанной группы. |

## social.review_proofs

Владелец — social/servers. Файл — `source/module/social/src/servers/verification.rs`. Миграция — `source/database/migrations/0024_social_projects.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>project_id uuid<br>account_id uuid?<br>proof_digest bytea<br>issuer_id uuid<br>expires_at timestamptz<br>consumed_at timestamptz? |
| Ключи | PK(id)<br>UQ(proof_digest)<br>FK(project_id) → social.game_projects.id |
| Индексы | (expires_at,id)<br>(issuer_id,project_id,id) |
| Хранение | Предлагаемый предел 24 часа после истечения. Очистка без обращения к недоступному объекту в публичной выдаче. |
| Ограничения | Одноразовость проверяется атомарным UPDATE с условием consumed_at IS NULL. Ограничения интеграции, игры и проекта обязательны. |

## social.server_observations

Владелец — social/servers. Файл — `source/module/social/src/servers/monitoring.rs`. Миграция — `source/database/migrations/0026_social_monitoring.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | server_id uuid<br>measured_at timestamptz<br>state text<br>players_online int?<br>player_limit int?<br>latency_ms int?<br>adapter_version text |
| Ключи | PK(server_id,measured_at)<br>FK(server_id) → social.project_servers.id |
| Индексы | (measured_at)<br>(server_id,measured_at DESC) |
| Хранение | Предлагаемый предел 90 дней для связанных с участником событий. Агрегаты хранятся отдельно. |
| Ограничения | Будущая миграция. Сырое наблюдение не хранит персональные сведения игроков. |

## social.thread_marks

Владелец — social/community. Файл — `source/module/social/src/community/discussions.rs`. Миграция — `source/database/migrations/0010_discussions.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | thread_id uuid<br>account_id uuid<br>kind text<br>cursor_at timestamptz?<br>cursor_id uuid?<br>created_at timestamptz |
| Ключи | PK(thread_id,account_id,kind)<br>FK(thread_id) → social.threads.id |
| Индексы | (account_id,kind,created_at DESC) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Позиция чтения монотонна<br>закладка и подписка независимы. |

## social.threads

Владелец — social/community. Файл — `source/module/social/src/community/discussions.rs`. Миграция — `source/database/migrations/0010_discussions.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>context_kind text<br>context_id uuid<br>board_id uuid?<br>author_id uuid<br>state text<br>title text<br>visibility text<br>bumped_at timestamptz<br>answer_id uuid? |
| Ключи | PK(id)<br>UQ(public_id) |
| Индексы | (board_id,state,bumped_at DESC,id)<br>(context_kind,context_id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Один встроенный тред на тип и объект, форум может иметь много тем. Доступ повторно вычисляет приложенческий шлюз. |

## social.wiki_links

Владелец — social/publishing. Файл — `source/module/social/src/publishing/wiki.rs`. Миграция — `source/database/migrations/0022_social_publishing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | revision_id uuid<br>target_page_id uuid<br>anchor text |
| Ключи | PK(revision_id,target_page_id,anchor)<br>FK(revision_id) → social.wiki_revisions.id<br>FK(target_page_id) → social.wiki_pages.id |
| Индексы | (target_page_id,revision_id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | Обратные ссылки из закрытых версий не выдавать гостю. |

## social.wiki_pages

Владелец — social/publishing. Файл — `source/module/social/src/publishing/wiki.rs`. Миграция — `source/database/migrations/0022_social_publishing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>public_id uuid<br>scope_kind text<br>scope_id uuid<br>locale text<br>slug text<br>published_revision_id uuid?<br>state text<br>last_reviewed_at timestamptz? |
| Ключи | PK(id)<br>UQ(public_id)<br>UQ(scope_kind,scope_id,locale,slug) |
| Индексы | (state,last_reviewed_at,id) |
| Хранение | До удаления или архивации владельцем. Учитывать связи и блокировку удаления по спору. |
| Ограничения | Переводы связаны редакциями, публикация требует контроля принадлежности страницы. |

## social.wiki_revisions

Владелец — social/publishing. Файл — `source/module/social/src/publishing/wiki.rs`. Миграция — `source/database/migrations/0022_social_publishing.sql`.

| Атрибут | Контракт |
| --- | --- |
| Столбцы | id uuid<br>page_id uuid<br>base_version_id uuid?<br>author_id uuid<br>reviewer_id uuid?<br>body_md text<br>state text<br>proposed_at timestamptz<br>resolved_at timestamptz? |
| Ключи | PK(id)<br>UQ(page_id,id)<br>FK(page_id) → social.wiki_pages.id<br>FK(page_id,base_version_id) → social.wiki_revisions(page_id,id) |
| Индексы | (page_id,proposed_at DESC,id)<br>(state,proposed_at,id) |
| Хранение | Срок определяется видимостью материала, аудитом и правом удаления. У закрытых версий ограниченный доступ. |
| Ограничения | FK актуальной версии составной. При устаревшей базе требуется слияние или повтор предложения. |
