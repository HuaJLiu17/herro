"""Double-click launcher (no console window)."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from herro.__main__ import main  # noqa: E402

sys.exit(main())
