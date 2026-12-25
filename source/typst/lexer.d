/// Fast `@nogc`-friendly Typst syntax tokenizer shared by Meditation and Folio.
module typst.lexer;

enum TypstTokenKind : ubyte
{
    plain,
    heading,
    keyword,
    funcCall,
    math,
    str,
    comment,
    label,
    ref_,
    emphasis,
    number,
    punctuation,
}

struct TypstToken
{
    uint start;
    uint length;
    TypstTokenKind kind;
}

enum TypstLexState : ubyte
{
    normal,
    inBlockComment,
    inMath,
}

private bool isTypstKeyword(const(char)[] word) @safe @nogc pure nothrow
{
    switch (word)
    {
    case "let", "set", "show", "import", "include", "if", "else", "for", "while",
         "in", "not", "and", "or", "return", "break", "continue", "context", "as",
         "true", "false", "none", "auto":
        return true;
    default:
        return false;
    }
}

private bool isIdentStart(char c) @safe @nogc pure nothrow
{
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_';
}

private bool isIdentChar(char c) @safe @nogc pure nothrow
{
    return isIdentStart(c) || (c >= '0' && c <= '9') || c == '-';
}

/// Tokenizes a single line of Typst markup, propagating block-comment & math states.
TypstToken[] tokenizeTypstLine(const(char)[] line, TypstLexState inState, out TypstLexState outState) @safe
{
    outState = inState;
    if (!line.length)
        return null;

    TypstToken[] toks;
    size_t i = 0;
    const n = line.length;

    if (inState == TypstLexState.inBlockComment)
    {
        size_t s = 0;
        while (i + 1 < n && !(line[i] == '*' && line[i + 1] == '/'))
            i++;
        if (i + 1 < n)
        {
            i += 2;
            outState = TypstLexState.normal;
        }
        else
            i = n;
        toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.comment);
        if (i >= n)
            return toks;
    }

    if (inState == TypstLexState.inMath)
    {
        size_t s = 0;
        while (i < n && line[i] != '$')
            i++;
        if (i < n)
        {
            i++;
            outState = TypstLexState.normal;
        }
        toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.math);
        if (i >= n)
            return toks;
    }

    // Heading lines (`= Title`, `== Sub`)
    size_t lead = i;
    while (lead < n && (line[lead] == ' ' || line[lead] == '\t'))
        lead++;
    if (i == 0 && lead < n && line[lead] == '=')
    {
        size_t eq = lead;
        while (eq < n && line[eq] == '=')
            eq++;
        if (eq < n && (line[eq] == ' ' || line[eq] == '\t'))
        {
            toks ~= TypstToken(0, cast(uint) n, TypstTokenKind.heading);
            return toks;
        }
    }

    while (i < n)
    {
        const c = line[i];
        // Line comment
        if (c == '/' && i + 1 < n && line[i + 1] == '/')
        {
            toks ~= TypstToken(cast(uint) i, cast(uint) (n - i), TypstTokenKind.comment);
            break;
        }
        // Block comment
        if (c == '/' && i + 1 < n && line[i + 1] == '*')
        {
            size_t s = i;
            i += 2;
            bool closed = false;
            while (i + 1 < n)
            {
                if (line[i] == '*' && line[i + 1] == '/')
                {
                    i += 2;
                    closed = true;
                    break;
                }
                i++;
            }
            if (!closed)
            {
                i = n;
                outState = TypstLexState.inBlockComment;
            }
            toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.comment);
            continue;
        }
        // Math span `$...$`
        if (c == '$')
        {
            size_t s = i++;
            bool closed = false;
            while (i < n)
            {
                if (line[i] == '\\' && i + 1 < n)
                {
                    i += 2;
                    continue;
                }
                if (line[i] == '$')
                {
                    i++;
                    closed = true;
                    break;
                }
                i++;
            }
            if (!closed)
                outState = TypstLexState.inMath;
            toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.math);
            continue;
        }
        // String literal
        if (c == '"')
        {
            size_t s = i++;
            while (i < n)
            {
                if (line[i] == '\\' && i + 1 < n)
                {
                    i += 2;
                    continue;
                }
                if (line[i] == '"')
                {
                    i++;
                    break;
                }
                i++;
            }
            toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.str);
            continue;
        }
        // Hash expression `#let`, `#show`, `#underline[...]`
        if (c == '#' && i + 1 < n && isIdentStart(line[i + 1]))
        {
            size_t s = i++;
            while (i < n && isIdentChar(line[i]))
                i++;
            auto word = line[s + 1 .. i];
            toks ~= TypstToken(cast(uint) s, cast(uint) (i - s),
                isTypstKeyword(word) ? TypstTokenKind.keyword : TypstTokenKind.funcCall);
            continue;
        }
        // Label `<eq:1>`
        if (c == '<' && i + 1 < n && isIdentStart(line[i + 1]))
        {
            size_t s = i;
            size_t j = i + 1;
            while (j < n && (isIdentChar(line[j]) || line[j] == ':' || line[j] == '.'))
                j++;
            if (j < n && line[j] == '>')
            {
                i = j + 1;
                toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.label);
                continue;
            }
        }
        // Reference / citation `@key`
        if (c == '@' && i + 1 < n && isIdentStart(line[i + 1]))
        {
            size_t s = i++;
            while (i < n && (isIdentChar(line[i]) || line[i] == ':' || line[i] == '.'))
                i++;
            toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.ref_);
            continue;
        }
        // Numbers
        if (c >= '0' && c <= '9')
        {
            size_t s = i++;
            while (i < n && ((line[i] >= '0' && line[i] <= '9') || line[i] == '.' || line[i] == '%'))
                i++;
            toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.number);
            continue;
        }
        // Punctuation
        if (c == '(' || c == ')' || c == '[' || c == ']' || c == '{' || c == '}' || c == ',' || c == ':' || c == ';')
        {
            toks ~= TypstToken(cast(uint) i, 1, TypstTokenKind.punctuation);
            i++;
            continue;
        }
        // Plain run
        size_t s = i++;
        while (i < n && line[i] != '/' && line[i] != '$' && line[i] != '"' && line[i] != '#'
            && line[i] != '<' && line[i] != '@' && !(line[i] >= '0' && line[i] <= '9')
            && line[i] != '(' && line[i] != ')' && line[i] != '[' && line[i] != ']'
            && line[i] != '{' && line[i] != '}' && line[i] != ',' && line[i] != ':' && line[i] != ';')
            i++;
        toks ~= TypstToken(cast(uint) s, cast(uint) (i - s), TypstTokenKind.plain);
    }
    return toks;
}

unittest
{
    TypstLexState st;
    auto h = tokenizeTypstLine("== Introduction", TypstLexState.normal, st);
    assert(st == TypstLexState.normal);
    assert(h.length == 1 && h[0].kind == TypstTokenKind.heading);

    auto line = tokenizeTypstLine("#let x = $a + b$ <eq:1> // note", TypstLexState.normal, st);
    assert(st == TypstLexState.normal);
    assert(line[0].kind == TypstTokenKind.keyword);
    bool sawMath, sawLabel, sawComment;
    foreach (t; line)
    {
        if (t.kind == TypstTokenKind.math) sawMath = true;
        if (t.kind == TypstTokenKind.label) sawLabel = true;
        if (t.kind == TypstTokenKind.comment) sawComment = true;
    }
    assert(sawMath && sawLabel && sawComment);

    tokenizeTypstLine("/* open", TypstLexState.normal, st);
    assert(st == TypstLexState.inBlockComment);
    auto mid = tokenizeTypstLine("still comment */ ok", st, st);
    assert(st == TypstLexState.normal);
    assert(mid[0].kind == TypstTokenKind.comment);
}
