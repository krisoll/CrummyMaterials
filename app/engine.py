"""StableMaterials inference wrapper."""

from __future__ import annotations

import gc
import sys
import threading
import time
from io import BytesIO
from pathlib import Path
from typing import Any

import torch
from PIL import Image

from .config import DEFAULT_GUIDE_STRENGTH, MODEL_DIR, NATIVE_SIZE, size_plan
from .postprocess import resample_tileable

MAP_KEYS = ("basecolor", "normal", "height", "roughness", "metallic")


class ModelNotAvailable(RuntimeError):
    pass


class ModelEngine:
    """Loads one StableMaterials mode at a time and serializes generation."""

    def __init__(
        self, model_dir: Path = MODEL_DIR, gpu_lock: threading.RLock | None = None
    ) -> None:
        self.model_dir = Path(model_dir)
        self.device = "cuda" if torch.cuda.is_available() else "cpu"
        self.dtype = torch.float16 if self.device == "cuda" else torch.float32
        # Shared with other local engines (e.g. Background Remover) so only
        # one model runs inference on the GPU at a time.
        self.gpu_lock = gpu_lock if gpu_lock is not None else threading.RLock()

        self.state = "idle"  # idle | loading | ready | error | missing
        self.error: str | None = None
        self.mode: str | None = None
        self.pipe = None

        self._load_lock = threading.RLock()
        self._loaded_at: float | None = None
        if not self._files_present():
            self.state = "missing"

    # ------------------------------------------------------------------ status

    def _files_present(self) -> bool:
        return (self.model_dir / "model_index.json").is_file() and (
            self.model_dir / "pipeline.py"
        ).is_file()

    def device_info(self) -> dict[str, Any]:
        info: dict[str, Any] = {
            "device": self.device,
            "dtype": "float16" if self.dtype == torch.float16 else "float32",
            "torch": torch.__version__,
            "cuda": torch.version.cuda or "",
            "gpu_name": None,
            "vram_total_gb": None,
            "vram_free_gb": None,
        }
        if self.device == "cuda":
            try:
                info["gpu_name"] = torch.cuda.get_device_name(0)
                free, total = torch.cuda.mem_get_info(0)
                info["vram_total_gb"] = round(total / (1024**3), 2)
                info["vram_free_gb"] = round(free / (1024**3), 2)
            except Exception as exc:  # pragma: no cover - driver dependent
                info["gpu_error"] = str(exc)
        return info

    def status(self) -> dict[str, Any]:
        return {
            "state": self.state,
            "mode": self.mode,
            "error": self.error,
            "model_dir": str(self.model_dir),
            "model_files_present": self._files_present(),
            "loaded_at": self._loaded_at,
            **self.device_info(),
        }

    # ------------------------------------------------------------- load/unload

    def _unload_locked(self) -> None:
        self.pipe = None
        self.mode = None
        self._loaded_at = None
        gc.collect()
        if torch.cuda.is_available():
            torch.cuda.empty_cache()

    def _load_locked(self, mode: str) -> None:
        if self.pipe is not None and self.mode == mode and self.state == "ready":
            return

        self._unload_locked()

        if not self._files_present():
            self.state = "missing"
            self.error = (
                "StableMaterials snapshot not found. Run "
                "`.venv\\Scripts\\python.exe scripts\\download_model.py`."
            )
            raise ModelNotAvailable(self.error)

        self.state = "loading"
        self.mode = mode
        self.error = None

        try:
            from diffusers import DiffusionPipeline, LCMScheduler, UNet2DConditionModel

            subfolder = "unet_lcm" if mode == "lcm" else "unet"
            unet = UNet2DConditionModel.from_pretrained(
                str(self.model_dir),
                subfolder=subfolder,
                torch_dtype=self.dtype,
                local_files_only=True,
            )
            pipe = DiffusionPipeline.from_pretrained(
                str(self.model_dir),
                unet=unet,
                trust_remote_code=True,
                torch_dtype=self.dtype,
                local_files_only=True,
            )
            if mode == "lcm":
                pipe.scheduler = LCMScheduler.from_config(pipe.scheduler.config)

            pipe = pipe.to(self.device)
            pipe.set_progress_bar_config(disable=True)
            try:
                pipe.enable_vae_slicing()
            except Exception:
                pass

            self.pipe = pipe
            self.state = "ready"
            self._loaded_at = time.time()
        except Exception as exc:
            self.pipe = None
            self.state = "error"
            self.mode = None
            self.error = f"Failed to load StableMaterials: {exc}"
            gc.collect()
            if torch.cuda.is_available():
                torch.cuda.empty_cache()
            raise

    def load(self, mode: str = "lcm") -> None:
        with self.gpu_lock:
            with self._load_lock:
                self._load_locked(mode)

    def unload(self) -> None:
        with self.gpu_lock:
            with self._load_lock:
                self._unload_locked()
                if self._files_present():
                    self.state = "idle"

    # ---------------------------------------------------------------- generate

    @staticmethod
    def _load_png_prompt(path: Path) -> Image.Image:
        """Return a PngImageFile, which StableMaterials' type check accepts."""
        source = Image.open(path)
        source.load()
        rgb = source.convert("RGB")
        buf = BytesIO()
        rgb.save(buf, format="PNG")
        buf.seek(0)
        prompt_image = Image.open(buf)
        prompt_image.load()
        return prompt_image

    # ------------------------------------------------------------- embeddings

    def _encode_image_embedding(self, image: Image.Image) -> torch.Tensor:
        assert self.pipe is not None
        inputs = self.pipe.processor(images=image, return_tensors="pt")
        inputs["pixel_values"] = inputs["pixel_values"].to(self.device)
        with torch.inference_mode():
            outputs = self.pipe.vision_encoder(**inputs)
        return outputs.image_embeds.unsqueeze(1).float().cpu()

    def _encode_text_embedding(self, text: str) -> torch.Tensor:
        assert self.pipe is not None
        inputs = self.pipe.tokenizer(text, padding=True, return_tensors="pt")
        inputs["input_ids"] = inputs["input_ids"].to(self.device)
        inputs["attention_mask"] = inputs["attention_mask"].to(self.device)
        with torch.inference_mode():
            outputs = self.pipe.text_encoder(**inputs)
        return outputs.text_embeds.unsqueeze(1).float().cpu()

    @staticmethod
    def _blend_embeddings(
        image_embedding: torch.Tensor, text_embedding: torch.Tensor, text_weight: float
    ) -> torch.Tensor:
        """Mix CLIP image and text projections in their shared embedding space."""
        # Raw CLIP projections are used directly by the pipeline (no L2 norm),
        # so a plain weighted mix preserves the model's expected magnitudes.
        return (1.0 - text_weight) * image_embedding + text_weight * text_embedding

    @staticmethod
    def _center_crop_tensor(tensor: torch.Tensor, height: int, width: int) -> torch.Tensor:
        top = (tensor.shape[-2] - height) // 2
        left = (tensor.shape[-1] - width) // 2
        return tensor[..., top : top + height, left : left + width]

    def _generate_dual_guidance(
        self,
        *,
        reference_image: Image.Image,
        text_embedding: torch.Tensor,
        negative_prompt: str | None,
        text_weight: float,
        render_size: int,
        steps: int,
        guidance: float,
        tileable: bool,
        plan: dict[str, Any],
        generator: torch.Generator,
    ) -> dict[str, Image.Image]:
        """Standard-mode denoising with image and text as separate conditions.

        The Standard UNet is CFG-trained. Instead of averaging the two CLIP
        embeddings, each condition gets its own CFG direction relative to the
        unconditional (negative) prediction:
            eps = eps_uncond + s * [(1-w)(eps_img - eps_uncond) + w(eps_txt - eps_uncond)]
        The three UNet passes run sequentially to keep VRAM usage below the
        batch-of-two CFG baseline on 12 GB cards, including patched sizes.
        """
        pipe = self.pipe
        assert pipe is not None
        unet = pipe.unet
        dtype = unet.dtype
        module = sys.modules.get(pipe.__class__.__module__)
        if (
            module is None
            or not hasattr(module, "rolled_conv")
            or not hasattr(module, "tiled_attn")
            or not hasattr(module, "postprocess")
        ):
            raise RuntimeError("StableMaterials pipeline helpers are unavailable.")

        image_emb = self._encode_image_embedding(reference_image).to(
            device=self.device, dtype=dtype
        )
        text_emb = text_embedding.to(device=self.device, dtype=dtype)
        if negative_prompt:
            uncond_emb = self._encode_text_embedding(negative_prompt).to(
                device=self.device, dtype=dtype
            )
        else:
            # Match the pipeline's default negative condition (black image).
            uncond_emb = self._encode_image_embedding(
                Image.new("RGB", (512, 512), (0, 0, 0))
            ).to(device=self.device, dtype=dtype)

        height = width = int(render_size)
        vae_scale_factor = 2 ** (len(pipe.vae.config.block_out_channels) - 1)
        latent_shape = (
            1,
            unet.config.in_channels,
            height // vae_scale_factor,
            width // vae_scale_factor,
        )
        latents = torch.randn(
            latent_shape, generator=generator, device=self.device, dtype=dtype
        )
        latents = latents * pipe.scheduler.init_noise_sigma

        pipe.scheduler.set_timesteps(int(steps), device=self.device)
        timesteps = pipe.scheduler.timesteps

        with torch.inference_mode():
            for i, t in enumerate(timesteps):
                latent_in = pipe.scheduler.scale_model_input(latents, t)
                past_mid = i >= len(timesteps) // 4
                scale_multiplier = latent_in.shape[-1] // unet.config.sample_size
                with module.rolled_conv(enabled=bool(tileable) and past_mid):
                    with module.tiled_attn(
                        enabled=bool(plan["patched"]),
                        scale_multiplier=scale_multiplier,
                    ):
                        eps_uncond = unet(
                            latent_in, t, encoder_hidden_states=uncond_emb, return_dict=False
                        )[0]
                        eps_image = unet(
                            latent_in, t, encoder_hidden_states=image_emb, return_dict=False
                        )[0]
                        eps_text = unet(
                            latent_in, t, encoder_hidden_states=text_emb, return_dict=False
                        )[0]
                delta = (1.0 - text_weight) * (eps_image - eps_uncond) + text_weight * (
                    eps_text - eps_uncond
                )
                noise_pred = eps_uncond + float(guidance) * delta
                latents = pipe.scheduler.step(
                    noise_pred, t, latents, return_dict=False
                )[0]

            decode_latents = latents
            if tileable:
                l_height = height // vae_scale_factor
                l_width = width // vae_scale_factor
                pad = l_height // 4
                decode_latents = self._center_crop_tensor(
                    decode_latents.repeat(1, 1, 3, 3),
                    l_height + pad,
                    l_width + pad,
                )
            image = pipe.vae.decode(
                decode_latents / pipe.vae.config.scaling_factor,
                return_dict=False,
                generator=generator,
            )[0]
            image = self._center_crop_tensor(image, height, width)
            materials = module.postprocess(image, output_type="pil")

        material = materials[0]
        return {key: getattr(material, key).copy() for key in MAP_KEYS}

    # ---------------------------------------------------------------- generate

    def generate(
        self,
        *,
        prompt: str = "",
        negative_prompt: str = "",
        mode: str = "lcm",
        steps: int = 4,
        guidance: float = 7.5,
        seed: int = 0,
        reference_path: Path | None = None,
        size: int = NATIVE_SIZE,
        guide_prompt: str = "",
        guide_strength: float = DEFAULT_GUIDE_STRENGTH,
    ) -> tuple[dict[str, Image.Image], float, dict[str, Any]]:
        """Generate one tileable material, holding the shared GPU lock."""
        with self.gpu_lock:
            return self._generate_locked(
                prompt=prompt,
                negative_prompt=negative_prompt,
                mode=mode,
                steps=steps,
                guidance=guidance,
                seed=seed,
                reference_path=reference_path,
                size=size,
                guide_prompt=guide_prompt,
                guide_strength=guide_strength,
            )

    def _generate_locked(
        self,
        *,
        prompt: str = "",
        negative_prompt: str = "",
        mode: str = "lcm",
        steps: int = 4,
        guidance: float = 7.5,
        seed: int = 0,
        reference_path: Path | None = None,
        size: int = NATIVE_SIZE,
        guide_prompt: str = "",
        guide_strength: float = DEFAULT_GUIDE_STRENGTH,
    ) -> tuple[dict[str, Image.Image], float, dict[str, Any]]:
        """Generate one tileable material.

        Returns (maps, seconds, info). `size` is the final output size; maps
        are rendered natively at 512/768/1024 and resampled when the requested
        size differs from the render resolution. When a reference image is
        combined with guide_prompt, Standard mode uses dual-condition CFG while
        LCM mode blends the CLIP image/text embeddings.
        """
        started = time.perf_counter()
        plan = size_plan(int(size))
        render_size = plan["render_size"]
        prompt = prompt.strip()
        guide_text = guide_prompt.strip()
        with self._load_lock:
            self._load_locked(mode)
            assert self.pipe is not None

            reference_image: Image.Image | None = None
            if reference_path is not None:
                reference_image = self._load_png_prompt(Path(reference_path))
                positive: Any = reference_image
            else:
                guide_text = ""
                positive = prompt
                if not positive:
                    raise ValueError("A prompt or reference image is required.")

            text_weight = (
                min(1.0, max(0.0, float(guide_strength)))
                if reference_image is not None and guide_text
                else 0.0
            )
            generator = torch.Generator(device=self.device).manual_seed(int(seed))
            negative = negative_prompt.strip() or None
            guide_method: str | None = None

            try:
                if reference_image is not None and guide_text and text_weight > 0.0:
                    image_emb = self._encode_image_embedding(reference_image)
                    text_emb = self._encode_text_embedding(guide_text)
                    if mode == "standard":
                        maps = self._generate_dual_guidance(
                            reference_image=reference_image,
                            text_embedding=text_emb,
                            negative_prompt=negative,
                            text_weight=text_weight,
                            render_size=render_size,
                            steps=int(steps),
                            guidance=float(guidance),
                            tileable=True,
                            plan=plan,
                            generator=generator,
                        )
                        guide_method = "dual_cfg"
                    else:
                        blended = self._blend_embeddings(image_emb, text_emb, text_weight)
                        with torch.inference_mode():
                            result = self.pipe(
                                prompt=None,
                                prompt_embeds=blended.to(
                                    device=self.device, dtype=self.pipe.unet.dtype
                                ),
                                negative_prompt=negative,
                                height=render_size,
                                width=render_size,
                                num_inference_steps=int(steps),
                                guidance_scale=float(guidance),
                                tileable=True,
                                patched=bool(plan["patched"]),
                                generator=generator,
                            )
                        material = result.images[0]
                        maps = {key: getattr(material, key).copy() for key in MAP_KEYS}
                        del result, material
                        guide_method = "embedding_blend"
                else:
                    with torch.inference_mode():
                        result = self.pipe(
                            prompt=positive,
                            negative_prompt=negative,
                            height=render_size,
                            width=render_size,
                            num_inference_steps=int(steps),
                            guidance_scale=float(guidance),
                            tileable=True,
                            patched=bool(plan["patched"]),
                            generator=generator,
                        )

                    material = result.images[0]
                    maps = {key: getattr(material, key).copy() for key in MAP_KEYS}
                    del result, material
            finally:
                # The caching allocator otherwise holds the denoising working
                # set after a job. On a 12 GB card, running a few 1024 px jobs
                # pushes Windows into VRAM paging and slows generation ~25x.
                if self.device == "cuda":
                    torch.cuda.empty_cache()

            if plan["resampled"]:
                maps = {
                    key: resample_tileable(image, plan["size"])
                    for key, image in maps.items()
                }
            elapsed = time.perf_counter() - started
            conditioning = "reference_image" if reference_path else "text"
            if reference_image is not None and guide_method:
                conditioning = "reference_image+text"
            info = {
                "mode": mode,
                "steps": int(steps),
                "guidance": float(guidance),
                "seed": int(seed),
                "conditioning": conditioning,
                **plan,
            }
            if reference_image is not None:
                info["guide_strength"] = round(float(text_weight), 4)
                info["guide_method"] = guide_method
            return maps, elapsed, info
