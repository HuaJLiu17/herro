"""Compare local speech models on an explicitly saved corpus; never opens a microphone."""
import argparse
import json
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from herro.accuracy import run_comparison

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('--models', nargs='+', choices=['bark_pro', 'bark_pro_int8', 'whisper_turbo'], default=['bark_pro'])
    parser.add_argument('--receipt', required=True, type=Path)
    args = parser.parse_args()
    report = run_comparison(args.manifest, models=args.models, progress=lambda message: print(message, flush=True))
    args.receipt.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding='utf-8')
    print(json.dumps(report['summary'], indent=2))
