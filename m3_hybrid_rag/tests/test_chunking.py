from app.chunking import chunk_text, normalize_text


def test_normalization_removes_control_characters_and_collapses_whitespace():
    assert normalize_text(" A  B\r\n\n\nC\x00 ") == "A B\n\nC"


def test_chunking_is_deterministic_and_deduplicates_repeated_paragraphs():
    text = ("A sufficiently long paragraph about industrial manufacturing equipment and maintenance.\n\n" * 5)
    first = chunk_text(text, chunk_size=160, overlap=20, min_chars=30)
    second = chunk_text(text, chunk_size=160, overlap=20, min_chars=30)
    assert [x.content_hash for x in first] == [x.content_hash for x in second]
    assert len({x.content_hash for x in first}) == len(first)


def test_empty_text_returns_no_chunks():
    assert chunk_text(" ") == []


def test_pdf_page_markers_are_preserved_as_chunk_page_metadata():
    text = "[Page 1]\n" + ("Warehouse expansion and loading dock engineering evidence. " * 5) + "\n\n[Page 2]\n" + ("Dental clinic electrical and HVAC facility evidence. " * 5)
    chunks = chunk_text(text, chunk_size=300, overlap=20, min_chars=30)
    assert chunks
    assert {item.page for item in chunks} == {1, 2}
