"""Optional multilingual Whisper Turbo using the existing local ONNX runtime."""
import json
from pathlib import Path

MODEL_DIR = Path(__file__).resolve().parent.parent / "models" / "whisper-turbo"


class WhisperRecognizer:
    def __init__(self, model, language):
        self.model, self.language = model, language
        self.backend = f"Whisper Turbo / CPU int8 / {language or 'auto language'}"

    @classmethod
    def load(cls, language="auto"):
        import onnx_asr

        if not (MODEL_DIR / "onnx" / "encoder_model_int8.onnx").is_file():
            raise RuntimeError("Whisper Turbo is missing; run tools/install_whisper.ps1")
        config = json.loads((MODEL_DIR / "generation_config.json").read_text(encoding="utf-8"))
        if language != "auto" and f"<|{language}|>" not in config.get("lang_to_id", {}):
            raise ValueError("Choose a supported Whisper language code or auto")
        model = onnx_asr.load_model("whisper", MODEL_DIR, quantization="int8", providers=["CPUExecutionProvider"])
        return cls(model, None if language == "auto" else language)

    def recognize(self, audio):
        return self.model.recognize(audio, language=self.language)
