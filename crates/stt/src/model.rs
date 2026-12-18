//! Whisper's encoder and decoder, from candle-transformers 0.9.2 (`models/whisper/model.rs`, MIT OR
//! Apache-2.0), itself after `OpenAI`'s `whisper/model.py`. Changed here: tracing spans removed,
//! plain `candle_nn` linear layers, and each decoder layer can keep its cross-attention weights so
//! words can be timed against the audio.

use candle_core::{D, Device, IndexOp, Result, Tensor};
use candle_nn::{
    Conv1d, Conv1dConfig, Embedding, LayerNorm, Linear, Module, VarBuilder, embedding, linear,
    linear_no_bias,
};
use candle_transformers::models::whisper::Config;

fn conv1d(
    in_channels: usize,
    out_channels: usize,
    kernel_size: usize,
    config: Conv1dConfig,
    vb: &VarBuilder,
) -> Result<Conv1d> {
    let weight = vb.get((out_channels, in_channels, kernel_size), "weight")?;
    let bias = vb.get(out_channels, "bias")?;
    Ok(Conv1d::new(weight, Some(bias), config))
}

fn layer_norm(size: usize, vb: &VarBuilder) -> Result<LayerNorm> {
    let weight = vb.get(size, "weight")?;
    let bias = vb.get(size, "bias")?;
    Ok(LayerNorm::new(weight, bias, 1e-5))
}

#[derive(Debug, Clone)]
struct MultiHeadAttention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    n_head: usize,
    kv_cache: Option<(Tensor, Tensor)>,
    /// The attention weights of the last pass, `[batch, head, query, key]`, when kept.
    weights: Option<Tensor>,
}

impl MultiHeadAttention {
    fn load(n_state: usize, n_head: usize, vb: &VarBuilder) -> Result<Self> {
        Ok(Self {
            query: linear(n_state, n_state, vb.pp("q_proj"))?,
            key: linear_no_bias(n_state, n_state, vb.pp("k_proj"))?,
            value: linear(n_state, n_state, vb.pp("v_proj"))?,
            out: linear(n_state, n_state, vb.pp("out_proj"))?,
            n_head,
            kv_cache: None,
            weights: None,
        })
    }

    fn forward(
        &mut self,
        x: &Tensor,
        xa: Option<&Tensor>,
        mask: Option<&Tensor>,
        flush_cache: bool,
        keep: bool,
    ) -> Result<Tensor> {
        let q = self.query.forward(x)?;
        let (k, v) = match xa {
            None => (self.key.forward(x)?, self.value.forward(x)?),
            Some(x) => {
                if flush_cache {
                    self.kv_cache = None;
                }
                if let Some((k, v)) = &self.kv_cache {
                    (k.clone(), v.clone())
                } else {
                    let k = self.key.forward(x)?;
                    let v = self.value.forward(x)?;
                    self.kv_cache = Some((k.clone(), v.clone()));
                    (k, v)
                }
            }
        };
        let (wv, weights) = self.qkv_attention(&q, &k, &v, mask)?;
        self.weights = keep.then_some(weights);
        self.out.forward(&wv)
    }

    fn reshape_head(&self, x: &Tensor) -> Result<Tensor> {
        let (n_batch, n_ctx, n_state) = x.dims3()?;
        x.reshape(&[n_batch, n_ctx, self.n_head, n_state / self.n_head])?
            .transpose(1, 2)
    }

    fn qkv_attention(
        &self,
        q: &Tensor,
        k: &Tensor,
        v: &Tensor,
        mask: Option<&Tensor>,
    ) -> Result<(Tensor, Tensor)> {
        let (_, n_ctx, n_state) = q.dims3()?;
        let scale = ((n_state / self.n_head) as f64).powf(-0.25);
        let q = (self.reshape_head(q)? * scale)?;
        let k = (self.reshape_head(k)?.transpose(2, 3)? * scale)?;
        let v = self.reshape_head(v)?.contiguous()?;
        let mut qk = q.matmul(&k)?;
        if let Some(mask) = mask {
            let mask = mask.i((0..n_ctx, 0..n_ctx))?;
            qk = qk.broadcast_add(&mask)?;
        }
        let w = candle_nn::ops::softmax_last_dim(&qk)?;
        let wv = w.matmul(&v)?.transpose(1, 2)?.flatten_from(2)?;
        Ok((wv, w))
    }
}

#[derive(Debug, Clone)]
struct ResidualAttentionBlock {
    attn: MultiHeadAttention,
    attn_ln: LayerNorm,
    cross_attn: Option<(MultiHeadAttention, LayerNorm)>,
    mlp_linear1: Linear,
    mlp_linear2: Linear,
    mlp_ln: LayerNorm,
}

impl ResidualAttentionBlock {
    fn load(n_state: usize, n_head: usize, ca: bool, vb: &VarBuilder) -> Result<Self> {
        let cross_attn = if ca {
            Some((
                MultiHeadAttention::load(n_state, n_head, &vb.pp("encoder_attn"))?,
                layer_norm(n_state, &vb.pp("encoder_attn_layer_norm"))?,
            ))
        } else {
            None
        };
        let n_mlp = n_state * 4;
        Ok(Self {
            attn: MultiHeadAttention::load(n_state, n_head, &vb.pp("self_attn"))?,
            attn_ln: layer_norm(n_state, &vb.pp("self_attn_layer_norm"))?,
            cross_attn,
            mlp_linear1: linear(n_state, n_mlp, vb.pp("fc1"))?,
            mlp_linear2: linear(n_mlp, n_state, vb.pp("fc2"))?,
            mlp_ln: layer_norm(n_state, &vb.pp("final_layer_norm"))?,
        })
    }

    fn forward(
        &mut self,
        x: &Tensor,
        xa: Option<&Tensor>,
        mask: Option<&Tensor>,
        flush_kv_cache: bool,
        keep: bool,
    ) -> Result<Tensor> {
        let attn =
            self.attn
                .forward(&self.attn_ln.forward(x)?, None, mask, flush_kv_cache, false)?;
        let mut x = (x + attn)?;
        if let Some((attn, ln)) = &mut self.cross_attn {
            x = (&x + attn.forward(&ln.forward(&x)?, xa, None, flush_kv_cache, keep)?)?;
        }
        let mlp = self.mlp_linear2.forward(
            &self
                .mlp_linear1
                .forward(&self.mlp_ln.forward(&x)?)?
                .gelu()?,
        )?;
        x + mlp
    }
}

fn sinusoids(length: usize, channels: usize, device: &Device) -> Result<Tensor> {
    let max_timescale = 10000f32;
    let log_timescale_increment = max_timescale.ln() / (channels / 2 - 1) as f32;
    let inv_timescales: Vec<_> = (0..channels / 2)
        .map(|i| (i as f32 * (-log_timescale_increment)).exp())
        .collect();
    let inv_timescales = Tensor::new(inv_timescales.as_slice(), device)?.unsqueeze(0)?;
    let arange = Tensor::arange(0, length as u32, device)?
        .to_dtype(candle_core::DType::F32)?
        .unsqueeze(1)?;
    let sh = (length, channels / 2);
    let scaled_time = (arange.broadcast_as(sh)? * inv_timescales.broadcast_as(sh)?)?;
    Tensor::cat(&[scaled_time.sin()?, scaled_time.cos()?], 1)
}

#[derive(Debug, Clone)]
pub struct AudioEncoder {
    conv1: Conv1d,
    conv2: Conv1d,
    positional_embedding: Tensor,
    blocks: Vec<ResidualAttentionBlock>,
    ln_post: LayerNorm,
}

impl AudioEncoder {
    fn load(vb: &VarBuilder, cfg: &Config) -> Result<Self> {
        let n_state = cfg.d_model;
        let conv = |stride| Conv1dConfig {
            padding: 1,
            stride,
            groups: 1,
            dilation: 1,
            cudnn_fwd_algo: None,
        };
        Ok(Self {
            conv1: conv1d(cfg.num_mel_bins, n_state, 3, conv(1), &vb.pp("conv1"))?,
            conv2: conv1d(n_state, n_state, 3, conv(2), &vb.pp("conv2"))?,
            positional_embedding: sinusoids(cfg.max_source_positions, n_state, vb.device())?,
            blocks: (0..cfg.encoder_layers)
                .map(|i| {
                    ResidualAttentionBlock::load(
                        n_state,
                        cfg.encoder_attention_heads,
                        false,
                        &vb.pp(format!("layers.{i}")),
                    )
                })
                .collect::<Result<Vec<_>>>()?,
            ln_post: layer_norm(n_state, &vb.pp("layer_norm"))?,
        })
    }

    pub fn forward(&mut self, x: &Tensor) -> Result<Tensor> {
        let x = self.conv1.forward(x)?.gelu()?;
        let x = self.conv2.forward(&x)?.gelu()?;
        let x = x.transpose(1, 2)?;
        let (_, seq_len, _) = x.dims3()?;
        let mut x = x.broadcast_add(&self.positional_embedding.narrow(0, 0, seq_len)?)?;
        for block in &mut self.blocks {
            x = block.forward(&x, None, None, true, false)?;
        }
        self.ln_post.forward(&x)
    }
}

#[derive(Debug, Clone)]
pub struct TextDecoder {
    token_embedding: Embedding,
    positional_embedding: Tensor,
    blocks: Vec<ResidualAttentionBlock>,
    ln: LayerNorm,
    mask: Tensor,
}

impl TextDecoder {
    fn load(vb: &VarBuilder, cfg: &Config) -> Result<Self> {
        let n_state = cfg.d_model;
        let n_ctx = cfg.max_target_positions;
        let mask: Vec<_> = (0..n_ctx)
            .flat_map(|i| (0..n_ctx).map(move |j| if j > i { f32::NEG_INFINITY } else { 0f32 }))
            .collect();
        Ok(Self {
            token_embedding: embedding(cfg.vocab_size, n_state, vb.pp("embed_tokens"))?,
            positional_embedding: vb.get((n_ctx, n_state), "embed_positions.weight")?,
            blocks: (0..cfg.decoder_layers)
                .map(|i| {
                    ResidualAttentionBlock::load(
                        n_state,
                        cfg.decoder_attention_heads,
                        true,
                        &vb.pp(format!("layers.{i}")),
                    )
                })
                .collect::<Result<Vec<_>>>()?,
            ln: layer_norm(n_state, &vb.pp("layer_norm"))?,
            mask: Tensor::from_vec(mask, (n_ctx, n_ctx), vb.device())?,
        })
    }

    /// Runs the decoder over `x` (`[batch, tokens]`) against the encoded audio. With `keep`, each
    /// layer keeps its cross-attention weights for [`Self::cross_attention`].
    pub fn forward(
        &mut self,
        x: &Tensor,
        xa: &Tensor,
        flush_kv_cache: bool,
        keep: bool,
    ) -> Result<Tensor> {
        let last = x.dim(D::Minus1)?;
        let token_embedding = self.token_embedding.forward(x)?;
        let positional_embedding = self.positional_embedding.narrow(0, 0, last)?;
        let mut x = token_embedding.broadcast_add(&positional_embedding)?;
        for block in &mut self.blocks {
            x = block.forward(&x, Some(xa), Some(&self.mask), flush_kv_cache, keep)?;
        }
        self.ln.forward(&x)
    }

    pub fn final_linear(&self, x: &Tensor) -> Result<Tensor> {
        let b_size = x.dim(0)?;
        let w = self.token_embedding.embeddings().broadcast_left(b_size)?;
        x.matmul(&w.t()?)
    }

    /// Each layer's cross-attention weights from the last pass that kept them,
    /// `[batch, head, token, audio frame]`.
    pub fn cross_attention(&self, layer: usize) -> Option<&Tensor> {
        self.blocks
            .get(layer)?
            .cross_attn
            .as_ref()?
            .0
            .weights
            .as_ref()
    }
}

#[derive(Debug, Clone)]
pub struct Whisper {
    pub encoder: AudioEncoder,
    pub decoder: TextDecoder,
}

impl Whisper {
    pub fn load(vb: &VarBuilder, config: &Config) -> Result<Self> {
        Ok(Self {
            encoder: AudioEncoder::load(&vb.pp("model.encoder"), config)?,
            decoder: TextDecoder::load(&vb.pp("model.decoder"), config)?,
        })
    }
}
