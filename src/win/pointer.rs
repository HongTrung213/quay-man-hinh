//! Vẽ con trỏ chuột lên khung hình. Desktop Duplication trả con trỏ riêng, còn bộ co giãn video
//! của GPU không giữ được phần trong suốt, nên phải tự hòa màu bằng một shader nhỏ.

use std::ffi::c_void;
use windows::core::{s, w, Error, Interface, Result, HRESULT, PCSTR};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::System::LibraryLoader::*;

const SHADER: &str = "
Texture2D<float4> image : register(t0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
V vs(uint i : SV_VertexID) {
    V v;
    v.uv = float2(i & 1, i >> 1);
    v.pos = float4(v.uv.x * 2 - 1, 1 - v.uv.y * 2, 0, 1);
    return v;
}
float4 ps(V v) : SV_Target {
    uint w, h;
    image.GetDimensions(w, h);
    return image.Load(int3(v.uv * float2(w, h), 0));
}";

pub struct Pointer {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
}

type D3DCompile = unsafe extern "system" fn(
    *const c_void, usize, PCSTR, *const c_void, *const c_void, PCSTR, PCSTR, u32, u32, *mut *mut c_void, *mut *mut c_void,
) -> HRESULT;

/// Trình biên dịch shader chỉ cần một lần, nên nạp rồi nhả ngay để không giữ RAM.
fn compile() -> Result<(Vec<u8>, Vec<u8>)> {
    unsafe {
        let dll = LoadLibraryExW(w!("d3dcompiler_47.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let result = (|| {
            let f = GetProcAddress(dll, s!("D3DCompile")).ok_or_else(Error::from_win32)?;
            let f: D3DCompile = std::mem::transmute(f);
            let one = |entry, target| -> Result<Vec<u8>> {
                let mut code = std::ptr::null_mut();
                let null = std::ptr::null();
                f(SHADER.as_ptr() as _, SHADER.len(), PCSTR::null(), null, null, entry, target, 0, 0, &mut code, std::ptr::null_mut()).ok()?;
                let code = ID3DBlob::from_raw(code);
                Ok(std::slice::from_raw_parts(code.GetBufferPointer() as *const u8, code.GetBufferSize()).to_vec())
            };
            Ok((one(s!("vs"), s!("vs_4_0"))?, one(s!("ps"), s!("ps_4_0"))?))
        })();
        _ = FreeLibrary(dll);
        result
    }
}

impl Pointer {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let (v, p) = compile()?;
        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_SRC_ALPHA, DestBlend: D3D11_BLEND_INV_SRC_ALPHA, BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ZERO, DestBlendAlpha: D3D11_BLEND_ONE, BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let raster = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() };
        let (mut vs, mut ps, mut b, mut r) = (None, None, None, None);
        unsafe {
            device.CreateVertexShader(&v, None, Some(&mut vs))?;
            device.CreatePixelShader(&p, None, Some(&mut ps))?;
            device.CreateBlendState(&blend, Some(&mut b))?;
            device.CreateRasterizerState(&raster, Some(&mut r))?;
        }
        Ok(Pointer { vs: vs.unwrap(), ps: ps.unwrap(), blend: b.unwrap(), raster: r.unwrap() })
    }

    /// `at`: góc trên trái, tính theo điểm ảnh của khung hình; phần tràn ra ngoài tự bị cắt.
    pub fn draw(&self, c: &ID3D11DeviceContext, onto: &ID3D11RenderTargetView, image: &ID3D11ShaderResourceView, at: (i32, i32), size: (i32, i32)) {
        let area = D3D11_VIEWPORT {
            TopLeftX: at.0 as f32, TopLeftY: at.1 as f32, Width: size.0 as f32, Height: size.1 as f32, MinDepth: 0.0, MaxDepth: 1.0,
        };
        unsafe {
            c.OMSetRenderTargets(Some(&[Some(onto.clone())]), None);
            c.OMSetBlendState(&self.blend, None, u32::MAX);
            c.RSSetState(&self.raster);
            c.RSSetViewports(Some(&[area]));
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(&self.ps, None);
            c.PSSetShaderResources(0, Some(&[Some(image.clone())]));
            c.Draw(4, 0);
            c.OMSetRenderTargets(None, None); // để bộ co giãn đọc được texture này
        }
    }
}
