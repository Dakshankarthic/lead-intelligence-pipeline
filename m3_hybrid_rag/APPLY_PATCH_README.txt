LEAD ENGINE M3 RETRIEVAL QUALITY PATCH

What this patch changes
1. MMR now considers the BM25 + vector Reciprocal Rank Fusion (RRF) relevance
   instead of selecting only by query-vector cosine similarity.
2. Default MMR lambda changes from 0.72 to 0.92. This strongly favours relevance
   over diversity, appropriate for the current single-target 25-query benchmark.
3. Search sends the same 0.92 value.
4. UI tooltip clarifies that the displayed /100 number is a relative RRF ranking
   signal, NOT a calibrated probability or trustworthy confidence score.
5. Adds a regression test for retaining stronger fused evidence.

Apply on Windows
1. Stop Lead Engine with Ctrl+C in the server PowerShell window.
2. Make a backup of these existing files in your project folder:
   app\retrieval.py
   app\schemas.py
   ui\index.html
   tests\test_retrieval.py
3. Extract this ZIP into:
   D:\LeadEngine\lead-intelligence-pipeline\m3_hybrid_rag
   Allow the four files to overwrite their matching paths.
4. Open PowerShell in that folder and run:
   .\.venv\Scripts\python.exe -m pytest -q
5. Start the server again:
   powershell -NoProfile -ExecutionPolicy Bypass -File .\START_WINDOWS.ps1
6. Open Evaluation and click Compare retrieval modes.
   Then run the 25-query benchmark and compare Hit Rate @ 5 / MRR.

Important
- This is an algorithmic improvement, not a promise of 100% benchmark results.
- If any queries still miss, inspect their query and retrieved IDs before changing
  more parameters. The 25 labels are synthetic and one expected document is marked
  relevant for each query.
- The displayed /100 score is currently RRF normalized against the best candidate
  in that query. It cannot honestly be interpreted as relevance probability.
  A genuine 90-vs-below-50 score needs a separately calibrated reranker and
  graded human relevance labels.
- Do not delete the data folder, SQLite manifest, Chroma index, or .env while
  applying this patch.
