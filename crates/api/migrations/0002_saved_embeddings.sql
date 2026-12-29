-- What a starter means for the search, with the SHA-256 of the text it was made from. It counts only
-- while the text is still the same. Empty until it is needed: a former version of the server may
-- still add starters without it.
ALTER TABLE starters ADD COLUMN embedding REAL[];
ALTER TABLE starters ADD COLUMN embedding_of TEXT;
