import os

# Unit tests use deterministic local doubles; real Cross-Encoder loading is an integration test.
os.environ.setdefault("M3_CROSS_ENCODER_ENABLED", "false")
