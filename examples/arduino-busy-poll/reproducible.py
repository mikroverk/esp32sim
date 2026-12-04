# Pre-build script: fix __DATE__/__TIME__ (esp_app_desc's compile time) so rebuilds are byte-identical.
Import("env")  # noqa: F821 (PlatformIO SCons)
env["ENV"]["SOURCE_DATE_EPOCH"] = "1764806400"  # 2025-12-04 00:00:00 UTC
