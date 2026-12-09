"""Python vs Rust 等価テスト専用パッケージ。

Rust コア（hoikuict_core / nushift_core）がインストールされている環境でのみ
実行される等価テストを置く。Rust 未導入環境では conftest.py の skip により
テスト全体がスキップされる。
"""
