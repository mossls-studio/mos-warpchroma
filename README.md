# mos_色散扭曲 / mos_warpchroma

EffectCraft 外部效果辅助程序（`mos.warpchroma`，分类 `MOS 形变 / MOS Deform`）。

- 对应 AE 原插件：`S_WarpChroma`
- 状态：**v1.0.0 已完成实现与验证**
- 核心能力：多波段光谱色散扭曲——对红端（From）与蓝端（To）独立配置缩放距离（Z Dist）、旋转角度与 X/Y 偏移，中间波段采用白平衡归一化平滑光谱曲线积分（`∑ w_r = ∑ w_g = ∑ w_b = 1.0`），确保 `From == To` 或平坦中性区域保持纯白无偏色；支持径向镜头色散、色度增强、4 种边缘采样模式（Mirror / Clamp / Repeat / Transparent）、原 Alpha 保留与干湿混合（0% 逐位恒等）。

## 目录结构

```text
mos_色散扭曲/
  helper/
    Cargo.toml          Rust crate 配置（固定离线依赖版本）
    Cargo.lock          锁定依赖版本，支持 --offline 构建
    src/engine.rs       纯 Rust 多波段光谱扭曲渲染内核（无 serde_json / I/O / lang 依赖）
    src/manifest.rs     EffectCraft API 2 清单与参数解析（16 参数 / 17 flat 槽位）
    src/lang.rs         MOS Suite 多路径中英本地化加载器
    src/i18n.json       完整中英文名称、分类、分组与下拉项字典
    src/main.rs         Helper Protocol v1 通信壳（单输入，padding=false）
  tools/test_helper.py  协议/双语清单/渲染数值断言/EffectCraft CLI 端到端测试脚本
  tests/                测试输出目录（tests/out/ 不入库）
```

## 参数概览（16 参数 / 17 flat 槽位）

| 参数 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `center` | point | `[0.5, 0.5]` | 扭曲中心（运行时以缓冲区像素传入） |
| `steps` | slider (int) | `12` (`3..32`) | 光谱积分步数 |
| `curve` | slider | `0.0` (`-1..1`) | 中间光谱分布曲线偏移 |
| `from_z` / `to_z` | slider | `1.04` / `0.96` | 红端 / 蓝端缩放距离（Z Dist，`> 1` 拉远缩小） |
| `from_rotate` / `to_rotate` | angle | `0.0°` / `0.0°` | 红端 / 蓝端旋转角度 |
| `from_shift_x/y` / `to_shift_x/y` | slider | `0.0` px | 红端 / 蓝端偏移（按 `scale` 自动缩放） |
| `radial_warp` | slider | `0.0` (`-1..1`) | 差动径向桶形/枕形镜头色散 |
| `color_boost` | slider | `0.0%` (`-100..200%`) | 线性 Rec.709 预乘空间色度增强 |
| `wrap_mode` | popup | `Mirror` | 镜像 / 延展 / 重复 / 透明边界 |
| `preserve_alpha` | checkbox | `true` | 保留原图 Alpha（关闭时色散可向透明区溢出） |
| `mix` | slider | `100.0%` (`0..100%`) | 总体混合（0% 逐位恒等） |

## 构建与测试

```bash
cargo test --manifest-path helper/Cargo.toml --offline
cargo build --release --manifest-path helper/Cargo.toml --offline
mkdir -p dist
cp helper/target/release/effectcraft-helper-mos-warpchroma dist/effectcraft-helper-mos-warpchroma
chmod +x dist/effectcraft-helper-mos-warpchroma
python3 tools/test_helper.py dist/effectcraft-helper-mos-warpchroma
```

## 许可

Apache-2.0，见 `LICENSE`。
