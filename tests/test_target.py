from herro.target import Field, distance, is_editable, nearest

EDIT, DOC, COMBO = 50004, 50030, 50003


def test_distance():
    r = (100, 100, 200, 50)  # x 100-300, y 100-150
    assert distance(r, 150, 120) == 0
    assert distance(r, 90, 120) == 10
    assert distance(r, 150, 160) == 10
    assert distance(r, 303, 154) == 5


def test_nearest_prefers_closest_then_innermost():
    search = Field((0, 0, 400, 30))
    message = Field((0, 500, 400, 60))
    assert nearest([search, message], 200, 480) is message
    assert nearest([search, message], 200, 40) is search
    page = Field((0, 0, 1000, 1000))
    box = Field((100, 100, 300, 40))
    assert nearest([page, box], 150, 120) is box  # inside both: the smaller one
    assert nearest([], 0, 0) is None


def test_is_editable():
    rect = (0, 0, 300, 30)
    assert is_editable(EDIT, True, True, False, True, "Chrome", rect)          # chat prompt box
    assert not is_editable(DOC, True, True, True, True, "Chrome", rect)        # web page body
    assert not is_editable(EDIT, True, True, True, True, "Win32", rect)        # read-only box
    assert not is_editable(EDIT, False, True, False, True, "Win32", rect)      # not focusable
    assert not is_editable(EDIT, True, True, False, True, "Chrome", (0, 0, 0, 0))  # hidden
    assert is_editable(DOC, True, False, False, True, "Win32", rect)           # Word-style document
    assert not is_editable(DOC, True, False, False, True, "Chrome", rect)
    assert is_editable(EDIT, True, False, False, False, "Win32", rect)
    assert not is_editable(50000, True, True, False, False, "Qt", rect)       # a button with a Value
    assert is_editable(50026, True, True, False, True, "Chrome", rect)        # custom rich editor
    assert is_editable(COMBO, True, True, False, True, "Chrome", rect)        # Antigravity/web chat input
    assert is_editable(COMBO, True, True, False, False, "Win32", rect)        # editable combobox with value
    assert not is_editable(COMBO, True, True, True, False, "Win32", rect)     # read-only dropdown

