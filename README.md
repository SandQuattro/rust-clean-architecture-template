# rust-clean-architecture-template

Production-ready шаблон REST-сервиса на Rust (edition 2024, Rust `1.99.1`) — порт [go-clean-architecture-template](https://github.com/SandQuattro/go-clean-architecture-template) с тем же HTTP-контрактом (`application/problem+json`), слоями Clean Architecture, наблюдаемостью и явной защитой от перегрузки (load shedding `503` + таймауты).

## Быстрый старт

Пароли в git не хранятся — создайте `.env` для docker compose (`DB_PASSWORD` подхватится автоматически):

```bash
echo "DB_PASSWORD=$(openssl rand -hex 16)" > .env
DEBUG=true ENV_NAME=dev make cleandc   # поднять стек с чистой БД (make dc — сохранить том)
```

| Сервис | Адрес |
|---|---|
| API / OpenAPI (Scalar) | http://localhost:9001 / http://localhost:9001/docs |
| Метрики Prometheus | http://localhost:9001/metrics (Prometheus: http://localhost:9091) |
| Jaeger UI / Grafana | http://localhost:16687 / http://localhost:3001 (анонимный Admin, только `127.0.0.1`) |
| PostgreSQL | `localhost:5435` |

Локальный запуск без контейнера приложения (`make run` читает `DB_PASSWORD` из окружения, не из `.env`):

```bash
set -a; . ./.env; set +a
DB_HOST=localhost DB_PORT=5435 DB_USER=postgres DB_NAME=demo PG_POOL_MAX=4 ENV_NAME=dev make run
```

## Стек

Версии закреплены в `Cargo.toml` (`[workspace.dependencies]`) и `rust-toolchain.toml`:

- **Runtime / HTTP:** `tokio` 1.54, `axum` 0.8, `hyper` 1.12 (`hyper-util`), `tower` / `tower-http`
- **OpenAPI / Валидация:** `aide` 0.15 + `schemars` 0.9 (OpenAPI 3.1 из типов, Scalar UI), `garde` 0.23
- **БД:** PostgreSQL 16, `sqlx` 0.9 (`query!` проверяются при компиляции через `.sqlx/`, TLS `rustls + ring`)
- **Наблюдаемость:** `tracing` (JSON в prod с `trace_id`/`span_id`), OpenTelemetry (OTLP gRPC), `metrics` + Prometheus
- **Память и профилирование:** `tikv-jemallocator`, `jemalloc_pprof` (heap), `pprof` (CPU), опц. фича `tokio-console` (`console-subscriber`)
- **Качество кода (`./bin`):** `rustfmt`, `clippy` (`pedantic` + запрет `unsafe`/`unwrap`/`expect`/`panic`/`println`), `cargo-deny`, `cargo-machete`, `cargo-llvm-cov`, `sqlx-cli`

## Архитектура

```
crates/
  domain/            сущности, UserService, порт UserRepository, доменные ошибки (только thiserror)
  adapter-postgres/  PgUserRepository на sqlx (не знает про HTTP)
  adapter-http/      axum-хендлеры, DTO + garde, OpenAPI, порт UserUseCase (не знает про sqlx)
  app/               composition root: config, DB, telemetry, HTTP-сервер, роутер, profiling
integration-tests/   HTTP-тесты против живого сервиса
migrations/          SQL-миграции sqlx (.up.sql / .down.sql)
config/              config.toml, config.json
load-test/           нагрузочные сценарии k6
```

Зависимости строго однонаправленные (проверяются Cargo): `domain <- adapter-* <- app`.

## API и защита от перегрузки

Публичная схема генерируется автоматически: `GET /docs` (Scalar) и `GET /openapi.json`.

| Метод | Путь | Назначение |
|---|---|---|
| `GET` | `/users/{page}/{size}` | список пользователей (1-based, `size` `1..=1000`) |
| `GET` | `/users-with-orders/{page}/{size}` | пользователи с заказами |
| `GET` | `/user/{id}` | пользователь по ID |
| `POST` | `/user` | создать пользователя |
| `PUT` | `/user/{id}` | обновить имя (`id` только из пути) |
| `DELETE` | `/user/{id}` | удалить пользователя |
| `POST` | `/transfer` | перевод между счетами (атомарная транзакция, детерминированный `FOR UPDATE`) |

Служебные маршруты: `/livez`, `/readyz` (отдельный 1-connection пул, не зависит от перегрузки пула API), `/metrics`, `/`, а в `ENV_NAME=dev` — `/debug/pprof/heap` и `/debug/pprof/profile`.

**Перегрузка и таймауты:**
- Слои API: `catch-panic (500)` → `OTel span` (без `/livez`, `/readyz`, `/metrics`) → `metrics + access log` → `LoadShed + GlobalConcurrencyLimit (HTTP_MAX_CONCURRENCY)` → `HTTP_REQUEST_TIMEOUT (503)` → таймаут чтения тела (`408`) и лимит тела `64 KiB` (`413`). Пробы, `/metrics` и dev-маршруты не попадают под лимит.
- `statement_timeout` соединений пула API равен `HTTP_REQUEST_TIMEOUT` — отменённый клиентский запрос не держит слот БД и блокировки строк бесконечно.
- Graceful shutdown по `SIGINT`/`SIGTERM` укладывается в единый дедлайн `HTTP_SHUTDOWN_TIMEOUT` (дренаж соединений → закрытие пулов → сброс трейсов).

## Основные команды (`make help`)

```bash
# Проверки и форматирование
make check              # fmt --check + clippy (-D warnings) + cargo-deny + cargo-machete
make fmt                # форматировать код

# Тесты и покрытие
make tests-fast         # быстрые юнит-тесты без PostgreSQL (domain, adapter-http, app --lib)
make test-db            # поднять одноразовый Postgres (127.0.0.1:5436, trust)
make tests              # юнит- и DB-тесты (#[sqlx::test]) без integration-tests
make test-coverage      # HTML-отчёт покрытия (cargo-llvm-cov → target/llvm-cov/html; OPEN=1 открыть браузер)
make test-db-drop       # удалить тестовый контейнер
make test-integration   # интеграционные тесты в docker compose

# Миграции и sqlx offline
make new-migration name=add_something   # создать пару .up.sql / .down.sql
make migrations-status                  # статус миграций в БД compose
make sqlx-prepare                       # обновить .sqlx/ (нужен make test-db)

# Сборка и деплой
make build              # release-сборка с версией из git describe
make k8s-deploy         # деплой в Minikube (создаёт Secret из DB_PASSWORD)
```

## Конфигурация

Порядок загрузки: файл (`CONFIG_PATH` → `config/config.toml` → `config/config.json`), затем переменные окружения поверх. Длительности задаются в формате Go (`1m30s`, `500ms`); нулевые таймауты отклоняются на старте.

| Переменная | Умолчание | `config.json` | Назначение |
|---|---|---|---|
| `CONFIG_PATH` | — | | путь к файлу конфигурации |
| `APP_NAME` | пусто | `clean_architecture_template` | имя сервиса (`service.name`) |
| `ENV_NAME` | `dev` | `prod` | `prod`: JSON-логи; `dev`: включает `/debug/pprof/*` |
| `DEBUG` | `false` | `false` | уровень `DEBUG` и логирование SQL |
| `LOG_LEVEL` | `INFO` | `INFO` | уровень логов (не отключает OTel-спаны) |
| `TRACING_URL` | пусто | `jaeger:4317` | OTLP gRPC; пустое значение отключает экспорт |
| `HTTP_PORT` | `8000` | `8000` | порт HTTP |
| `HTTP_MAX_CONCURRENCY` | `256` | | общий лимит одновременных API-запросов (`503` сверх лимита) |
| `HTTP_REQUEST_TIMEOUT` | `30s` | | таймаут API-запроса и `statement_timeout` БД |
| `HTTP_READ_TIMEOUT` / `HTTP_WRITE_TIMEOUT` | `10s` / `10s` | | таймауты чтения (заголовки + тело) / прогресса записи в сокет |
| `HTTP_IDLE_TIMEOUT` / `HTTP_SHUTDOWN_TIMEOUT` | `60s` / `10s` | | простой keep-alive / дедлайн остановки |
| `DB_HOST` / `DB_PORT` | пусто / `0` | `postgres` / `5432` | адрес БД (поддерживает `host:port` в `DB_HOST`) |
| `DB_USER` / `DB_NAME` | пусто | `postgres` / `demo` | пользователь и имя БД |
| `DB_PASSWORD` | **обязательна** | | пароль БД (percent-encoded в DSN) |
| `DB_SSLMODE` | `disable` | | `disable`, `allow`, `prefer`, `require`, `verify-ca`, `verify-full` |
| `MIGRATIONS_DIR` | `migrations` | | каталог миграций (применяются на старте под advisory lock) |
| `PG_POOL_MAX` / `PG_POOL_MIN` | **обязательна** / `1` | `2` / — | размер пула соединений |
| `PG_POOL_CONN_TIMEOUT` | `5` (сек) | `2` | таймаут и пауза попыток подключения (до 10 попыток) |
| `PG_POOL_HEALTHCHECK` | `1` (мин) | `2` | `idle_timeout` пула в sqlx (пинг при выдаче после >1с простоя) |
| `PG_POOL_ACQUIRE_TIMEOUT` | `2s` | | ожидание свободного соединения из пула (`503` по таймауту) |

## Профилирование и бенчмарки

Все pprof-профили открываются стандартным `go tool pprof -http=:8080 <файл>` (маршруты доступны только при `ENV_NAME=dev`):

```bash
# Heap-профиль (Linux, нужен запуск с _RJEM_MALLOC_CONF; в compose — переменная MALLOC_CONF)
MALLOC_CONF=prof:true,prof_active:true,lg_prof_sample:19 ENV_NAME=dev make cleandc
make heapprof                                   # GET /debug/pprof/heap → app.heap

# CPU-профиль (Unix; параметры seconds=1..300, frequency=1..1000 Гц)
CPU_SECONDS=30 make cpuprof                     # GET /debug/pprof/profile → app.cpu

# Live-инспектор async-задач Tokio (опциональная фича, в prod не включается)
make run-console                                # gRPC на 127.0.0.1:6669, затем `tokio-console`

# Бенчмарк горячего пути (criterion)
make bench
```

В production для CPU-профилирования используются внешние `perf record -g -p <pid>` (Linux) или `samply record -p <pid>`.

## Нагрузочное тестирование (`k6`) и сравнение с Go

```bash
make load  [BASE_URL=http://localhost:9001] [TARGET=rust]
make spike [BASE_URL=http://localhost:9001] [TARGET=rust]
```

Прогон на одинаковом стенде (Apple M4 Pro, Docker 256M RAM, PostgreSQL 16, `PG_POOL_MAX=2`, 1000 пользователей / 10 000 заказов):

| Сценарий | Версия | RPS | p95, мс | p99, мс | Max, мс | Пик памяти (`docker stats` / RSS) |
|---|---|---:|---:|---:|---:|---:|
| `load` (50 VU) | Rust | 37,6 | 4,05 | 6,52 | — | 21,8 / 29,4 MiB |
| `load` (50 VU) | Go | 37,6 | 3,56 | 6,17 | — | 27,7 / 41,3 MiB |
| `spike` (до 2000 req/s) | Rust | 732,5 | 1,75 | 4,20 | 26,7 | 48,0 / 52,8 MiB |
| `spike` (до 2000 req/s) | Go | 732,3 | 2,14 | 7,45 | 228,0 | 88,2 / 81,5 MiB |

Оба стека прошли прогон без 5xx и проходят общий набор `integration-tests` (12/12).

## Скорость сборки, тесты и `git worktree`

Настройки шаблона учитывают главные узкие места крупных Rust-workspace (линковка, DWARF, I/O и работа нескольких AI-агентов в параллельных worktree):

- **Один integration-бинарь на крейт:** каждый верхнеуровневый `tests/*.rs` в Cargo линкуется в отдельный исполняемый файл со всеми зависимостями. Поэтому интеграционные тесты группируются в `tests/integration/main.rs` (`mod database; mod router; mod server;`). Отдельный файл в `tests/*.rs` заводится **только** при необходимости изоляции процесс-глобального состояния (как `crates/app/tests/panic_hook.rs` для `std::panic::set_hook`).
- **Облегчённый `dev`/`test` профиль (`Cargo.toml`):** `[profile.dev] debug = "line-tables-only"` и `[profile.dev.package."*"] debug = 0` (наследуется `test`) — убирают ~80–90% объёма DWARF из зависимостей и в разы ускоряют линковку, сохраняя `file:line` в паниках и backtrace. Для полной отладки в GDB/LLDB достаточно `CARGO_PROFILE_TEST_DEBUG=2` (или `CARGO_PROFILE_DEV_DEBUG=2`). Профиль `release` не стрипается — символы нужны для `jemalloc_pprof`.
- **Быстрый контур итераций:** на каждую правку используйте `cargo clippy -p <crate> --all-targets` (не запускает линковщик) + `make tests-fast` / точечный `cargo test -p app --test integration router::<test>`, а полный `make check && make tests` — как финальный гейт.
- **Тонкие нижние крейты:** `domain` зависит только от `thiserror`, адаптеры не зависят друг от друга — правка в HTTP или БД не пересобирает лишние части графа.
- **Локальное окружение хоста (`~/.cargo/config.toml`):** настройки ниже зависят от машины и намеренно не зашиты в репозиторий, но сильно ускоряют большие проекты и параллельные `git worktree`:
  - держите `CARGO_TARGET_DIR` на быстром обычном SSD/NVMe **без LVM VDO / блочной дедупликации** (и периодически чистите `cargo-sweep`);
  - при работе с несколькими `git worktree` подключите `sccache`, чтобы шарить скомпилированные крейты между ветками;
  - на Linux ставьте `mold` вместо стандартного линковщика, а на машинах со слабым диском ограничивайте `build.jobs`, чтобы N параллельных многопоточных линковщиков не упирались в I/O и RAM:

```toml
# ~/.cargo/config.toml (пример для Linux)
[build]
rustc-wrapper = "sccache"
# jobs = 4 # ограничить при слабом диске / большом числе worktree

[target.x86_64-unknown-linux-gnu]
linker = "clang"
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```
