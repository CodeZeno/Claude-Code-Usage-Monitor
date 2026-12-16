# Local D3D11 painter adaptation

Source: https://github.com/NekomaruQwQ/egui-directx11
Commit: 38201f9b9620a26c3e3740775fcaf24487f1dde1 (MIT OR Apache-2.0).
Only the library, licenses, shaders and shader compilation script are vendored.

- Use the same windows 0.101 bindings as the application for shared D3D11 interfaces.
- Use egui 0.38 without default fonts; the application supplies its font subsets.
- Consume ordered texture updates using the resolution and pixel accessors.
- Skip clear primitives for embedded views, which the dashboard does not use.
- Apply pixels_per_point once (it already includes user zoom).
- Clamp scissor rectangles to the render target.
- Apply texture frees after drawing, including empty frames.
- Use DEFAULT textures and UpdateSubresource for rectangular updates; do not
  assume mapped RowPitch equals width * 4. Validate update bounds.
- Honor each texture's filtering and wrap options; skip missing textures.
- Shaders remain the upstream precompiled shader-model-5 binaries. End users
  need neither a compiler DLL nor a DirectX SDK. Source and rebuild script are included.
