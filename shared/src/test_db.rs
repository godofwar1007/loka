use std::cell::RefCell;
use std::ops::Deref;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, PgConnection, PgPool};
use tokio::sync::OnceCell;
use uuid::Uuid;

static MIGRATOR: Migrator = sqlx::migrate!("../migrations");
static MIGRATED_URL: OnceCell<String> = OnceCell::const_new();
static TEMPLATE_READY: AtomicBool = AtomicBool::new(false);

thread_local! {
    static OWN: RefCell<Option<TestDb>> = const { RefCell::new(None) };
}

const ISOLATED_PREFIX: &str = "loka_iso_";
const MIGRATE_LOCK: i64 = 0x6c6f_6b61_7464_6231;
const TEMPLATE_LOCK: i64 = 0x6c6f_6b61_7464_6232;

fn is_truthy(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

pub fn required() -> bool {
    is_truthy(std::env::var("REQUIRE_TEST_DB").ok().as_deref())
}

fn resolve_url_from(test_db_url: Option<&str>, require_test_db: Option<&str>) -> Option<String> {
    if let Some(url) = test_db_url.map(str::trim).filter(|v| !v.is_empty()) {
        return Some(url.to_string());
    }
    if is_truthy(require_test_db) {
        panic!("REQUIRE_TEST_DB is set, but TEST_DATABASE_URL is unset or empty");
    }
    None
}

fn resolve_url() -> Option<String> {
    resolve_url_from(
        std::env::var("TEST_DATABASE_URL").ok().as_deref(),
        std::env::var("REQUIRE_TEST_DB").ok().as_deref(),
    )
}

fn default_max_connections() -> u32 {
    std::env::var("DATABASE_MAX_CONNECTIONS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(4)
}

fn fail_or_err<T>(err: anyhow::Error, context: &str) -> Result<T> {
    if required() {
        panic!("REQUIRE_TEST_DB is set, but {context}: {err:#}");
    }
    Err(err)
}

fn migration_file_name(version: i64, description: &str) -> String {
    format!("{version:03}_{}.sql", description.replace(' ', "_"))
}

async fn table_exists(conn: &mut PgConnection, name: &str) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, bool>("SELECT to_regclass($1) IS NOT NULL")
        .bind(name)
        .fetch_one(conn)
        .await?)
}

async fn adopt_legacy_ledger(conn: &mut PgConnection) -> Result<()> {
    if table_exists(conn, "_sqlx_migrations").await? || !table_exists(conn, "schema_migrations").await? {
        return Ok(());
    }
    let applied: Vec<String> = sqlx::query_scalar("SELECT version FROM schema_migrations")
        .fetch_all(&mut *conn)
        .await?;
    if applied.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "CREATE TABLE _sqlx_migrations (
           version BIGINT PRIMARY KEY,
           description TEXT NOT NULL,
           installed_on TIMESTAMPTZ NOT NULL DEFAULT now(),
           success BOOLEAN NOT NULL,
           checksum BYTEA NOT NULL,
           execution_time BIGINT NOT NULL
         )",
    )
    .execute(&mut *conn)
    .await?;
    for migration in MIGRATOR
        .iter()
        .filter(|m| applied.contains(&migration_file_name(m.version, &m.description)))
    {
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES ($1, $2, TRUE, $3, 0)",
        )
        .bind(migration.version)
        .bind(migration.description.as_ref())
        .bind(migration.checksum.as_ref())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn migrate_url(raw_url: &str) -> Result<()> {
    let options = PgConnectOptions::from_str(raw_url).context("invalid TEST_DATABASE_URL")?;
    let mut conn = PgConnection::connect_with(&options)
        .await
        .context("failed to connect to TEST_DATABASE_URL for migrations")?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATE_LOCK)
        .execute(&mut conn)
        .await
        .context("failed to acquire migration advisory lock")?;
    let result = async {
        adopt_legacy_ledger(&mut conn).await?;
        MIGRATOR.run(&mut conn).await.context("sqlx migrations failed")?;
        Ok(())
    }
    .await;
    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATE_LOCK)
        .execute(&mut conn)
        .await;
    let _ = conn.close().await;
    result
}

fn names_a_test(thread: Option<&str>) -> bool {
    thread.is_some_and(|name| name.contains("::"))
}

pub async fn url() -> Result<Option<String>> {
    let Some(raw) = resolve_url() else {
        return Ok(None);
    };
    if database_name(&raw)?.starts_with(ISOLATED_PREFIX) {
        return Ok(Some(raw));
    }
    if names_a_test(std::thread::current().name()) {
        if let Some(own) = OWN.with_borrow(|own| own.as_ref().map(|db| db.url.clone())) {
            return Ok(Some(own));
        }
        return match clone_template(&raw).await {
            Ok(db) => {
                let url = db.url.clone();
                OWN.with_borrow_mut(|own| *own = Some(db));
                Ok(Some(url))
            }
            Err(err) => fail_or_err(err, "TEST_DATABASE_URL failed to provision a database for this test"),
        };
    }
    let migrated = MIGRATED_URL
        .get_or_try_init(|| async {
            migrate_url(&raw).await?;
            Ok::<String, anyhow::Error>(raw.clone())
        })
        .await;
    match migrated {
        Ok(u) => Ok(Some(u.clone())),
        Err(err) => fail_or_err(err, "TEST_DATABASE_URL failed to connect or migrate"),
    }
}

pub async fn connect_with_max(max_connections: u32) -> Result<Option<PgPool>> {
    let Some(raw) = url().await? else {
        return Ok(None);
    };
    match PgPoolOptions::new()
        .max_connections(max_connections.max(1))
        .connect(&raw)
        .await
        .context("failed to create test PgPool")
    {
        Ok(pool) => Ok(Some(pool)),
        Err(err) => fail_or_err(err, "TEST_DATABASE_URL pool connection failed"),
    }
}

pub async fn connect() -> Result<Option<PgPool>> {
    connect_with_max(default_max_connections()).await
}

fn database_name(raw: &str) -> Result<String> {
    let parsed = url::Url::parse(raw).context("invalid TEST_DATABASE_URL")?;
    let name = parsed.path().trim_start_matches('/');
    anyhow::ensure!(!name.is_empty(), "TEST_DATABASE_URL must include a database name");
    Ok(name.to_string())
}

fn with_database(raw: &str, db_name: &str) -> Result<String> {
    let mut parsed = url::Url::parse(raw).context("invalid TEST_DATABASE_URL")?;
    parsed.set_path(&format!("/{db_name}"));
    Ok(parsed.to_string())
}

fn template_db_name(base_db: &str) -> String {
    let clean: String = base_db
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c.to_ascii_lowercase() } else { '_' })
        .take(48)
        .collect();
    let prefix = if clean.is_empty() { "loka".to_string() } else { clean };
    format!("{prefix}_tpl")
}

async fn drop_database(admin_url: &str, db_name: &str) -> Result<()> {
    let options = PgConnectOptions::from_str(admin_url)?;
    let mut conn = PgConnection::connect_with(&options).await?;
    sqlx::query(&format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)"))
        .execute(&mut conn)
        .await?;
    let _ = conn.close().await;
    Ok(())
}

struct TestDb {
    url: String,
    admin_url: String,
    name: String,
    cleaned: AtomicBool,
}

impl Drop for TestDb {
    fn drop(&mut self) {
        if self.cleaned.swap(true, Ordering::SeqCst) {
            return;
        }
        let admin_url = self.admin_url.clone();
        let name = self.name.clone();
        let _ = std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                let _ = rt.block_on(drop_database(&admin_url, &name));
            }
        })
        .join();
    }
}

pub struct IsolatedDb {
    pool: PgPool,
    db: TestDb,
}

impl IsolatedDb {
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn url(&self) -> &str {
        &self.db.url
    }

    pub async fn cleanup(self) -> Result<()> {
        self.db.cleaned.store(true, Ordering::SeqCst);
        self.pool.close().await;
        drop_database(&self.db.admin_url, &self.db.name).await
    }
}

impl Deref for IsolatedDb {
    type Target = PgPool;

    fn deref(&self) -> &Self::Target {
        &self.pool
    }
}

async fn clone_template(raw: &str) -> Result<TestDb> {
    let base_db = database_name(raw)?;
    let template_db = template_db_name(&base_db);
    let admin_url = with_database(raw, "postgres")?;
    let template_url = with_database(raw, &template_db)?;
    let isolated_name = format!("{ISOLATED_PREFIX}{}", Uuid::new_v4().simple());
    let isolated_url = with_database(raw, &isolated_name)?;

    let admin_opts = PgConnectOptions::from_str(&admin_url)?;
    let mut admin = PgConnection::connect_with(&admin_opts)
        .await
        .context("failed to connect to postgres maintenance database")?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(TEMPLATE_LOCK)
        .execute(&mut admin)
        .await
        .context("failed to acquire template advisory lock")?;

    let create_res: Result<()> = async {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(&template_db)
            .fetch_one(&mut admin)
            .await?;
        if !exists {
            sqlx::query(&format!("CREATE DATABASE \"{template_db}\""))
                .execute(&mut admin)
                .await
                .context("failed to create template database")?;
        }
        if !exists || !TEMPLATE_READY.load(Ordering::Acquire) {
            let tpl_opts = PgConnectOptions::from_str(&template_url)?;
            let mut tpl_conn = PgConnection::connect_with(&tpl_opts)
                .await
                .context("failed to connect to template database")?;
            let migrate_res = MIGRATOR
                .run(&mut tpl_conn)
                .await
                .context("failed to migrate template database");
            let _ = tpl_conn.close().await;
            migrate_res?;
            TEMPLATE_READY.store(true, Ordering::Release);
        }
        sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()")
            .bind(&template_db)
            .execute(&mut admin)
            .await?;
        sqlx::query(&format!("CREATE DATABASE \"{isolated_name}\" TEMPLATE \"{template_db}\""))
            .execute(&mut admin)
            .await
            .context("failed to clone isolated database from template")?;
        Ok(())
    }
    .await;

    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(TEMPLATE_LOCK)
        .execute(&mut admin)
        .await;
    let _ = admin.close().await;
    create_res?;

    Ok(TestDb {
        url: isolated_url,
        admin_url,
        name: isolated_name,
        cleaned: AtomicBool::new(false),
    })
}

async fn create_isolated_db(raw: &str, max_connections: u32) -> Result<IsolatedDb> {
    let db = clone_template(raw).await?;
    let pool = PgPoolOptions::new()
        .max_connections(max_connections.max(1))
        .connect(&db.url)
        .await
        .context("failed to connect to isolated test database")?;
    Ok(IsolatedDb { pool, db })
}

pub async fn connect_isolated_db_with_max(max_connections: u32) -> Result<Option<IsolatedDb>> {
    let Some(raw) = resolve_url() else {
        return Ok(None);
    };
    match create_isolated_db(&raw, max_connections).await {
        Ok(db) => Ok(Some(db)),
        Err(err) => fail_or_err(err, "TEST_DATABASE_URL failed to provision isolated database"),
    }
}

pub async fn connect_isolated_db() -> Result<Option<IsolatedDb>> {
    connect_isolated_db_with_max(default_max_connections()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "REQUIRE_TEST_DB is set, but TEST_DATABASE_URL is unset or empty")]
    fn require_test_db_panics_when_url_missing() {
        let _ = resolve_url_from(None, Some("1"));
    }

    #[test]
    #[should_panic(expected = "REQUIRE_TEST_DB is set, but TEST_DATABASE_URL is unset or empty")]
    fn require_test_db_true_panics_when_url_blank() {
        let _ = resolve_url_from(Some("   "), Some("true"));
    }

    #[test]
    #[should_panic(expected = "REQUIRE_TEST_DB is set, but TEST_DATABASE_URL is unset or empty")]
    fn require_test_db_yes_panics_when_url_missing() {
        let _ = resolve_url_from(None, Some("YES"));
    }

    #[test]
    fn resolves_url_without_require_flag() {
        assert_eq!(resolve_url_from(None, None), None);
        assert_eq!(resolve_url_from(Some(""), Some("0")), None);
        assert_eq!(resolve_url_from(None, Some("false")), None);
        assert_eq!(
            resolve_url_from(Some("postgres://u:p@127.0.0.1:5432/loka"), Some("1")).as_deref(),
            Some("postgres://u:p@127.0.0.1:5432/loka")
        );
    }

    #[test]
    fn database_url_helpers_preserve_credentials_and_query() {
        let raw = "postgres://loka:secret@127.0.0.1:5433/loka_test?sslmode=disable";
        assert_eq!(database_name(raw).unwrap(), "loka_test");
        assert_eq!(
            with_database(raw, "postgres").unwrap(),
            "postgres://loka:secret@127.0.0.1:5433/postgres?sslmode=disable"
        );
        assert_eq!(template_db_name("loka-test"), "loka_test_tpl");
    }

    #[tokio::test]
    async fn isolated_db_starts_migrated_and_cleans_up_on_drop() -> Result<()> {
        let Some(db) = connect_isolated_db().await? else {
            return Ok(());
        };
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE id <> '00000000-0000-0000-0000-000000000000'")
            .fetch_one(db.pool())
            .await?;
        assert_eq!(count, 0);
        let db_name = db.db.name.clone();
        let admin_url = db.db.admin_url.clone();
        drop(db);
        let opts = PgConnectOptions::from_str(&admin_url)?;
        let mut conn = PgConnection::connect_with(&opts).await?;
        let still_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(&db_name)
            .fetch_one(&mut conn)
            .await?;
        let _ = conn.close().await;
        assert!(!still_exists);
        Ok(())
    }

    #[tokio::test]
    async fn a_test_keeps_one_database_that_no_other_test_shares() -> Result<()> {
        let Some(first) = url().await? else {
            return Ok(());
        };
        assert_eq!(url().await?.as_deref(), Some(first.as_str()));
        let other = std::thread::Builder::new()
            .name("another::test".into())
            .spawn(|| tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(url()))?
            .join()
            .unwrap()?;
        assert_ne!(other.as_deref(), Some(first.as_str()));
        Ok(())
    }

    #[test]
    fn only_test_threads_get_their_own_database() {
        assert!(names_a_test(Some("runners::tests::a_lease_expires")));
        assert!(!names_a_test(Some("main")));
        assert!(!names_a_test(Some("tokio-runtime-worker")));
        assert!(!names_a_test(None));
    }
}
