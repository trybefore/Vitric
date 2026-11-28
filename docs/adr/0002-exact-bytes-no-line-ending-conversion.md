# The buffer keeps exact bytes, with no line-ending conversion

Many editors convert CRLF to LF when they load a file, and convert back on save. Vitric does not. The rope keeps the file text exactly, including `\r\n`. Only the BOM is removed, and the buffer keeps a flag for it.

The reason: an unedited file must be byte-for-byte the same after a save. A file with mixed line endings must not change unless the user edits it. A silent change to every line of a note gives a large diff in git and in sync tools, and this is a common problem on Windows.

**Consequences**
- Ropey counts `\r\n` as one line break. UAX #29 rule GB3 makes `\r\n` one grapheme. So cursor movement must use grapheme boundaries, never single chars.
- Enter inserts the file's dominant line ending. A file with no line break uses LF.
- Later stages that parse markdown (stage 2 and after) must accept `\r\n` in the text.
