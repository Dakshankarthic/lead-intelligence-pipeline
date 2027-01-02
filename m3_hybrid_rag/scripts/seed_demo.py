from app.config import Settings
from app.engine import HybridRetrievalEngine

if __name__ == "__main__":
    engine = HybridRetrievalEngine(Settings.from_env())
    print(engine.seed_demo())
