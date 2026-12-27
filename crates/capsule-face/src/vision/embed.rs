// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What a face looks like, with an ArcFace model. Its weights are stored as
//! half floats, and widened when loading.

use super::align::SIDE;
use super::Model;
use crate::Embedding;
use half::f16;
use prost::Message;
use tract_onnx::pb::{tensor_proto::DataType, ModelProto, TensorProto};
use tract_onnx::prelude::*;

const MODEL: &[u8] = include_bytes!("../../models/arcface.onnx");
/// Numbers in an embedding.
const LENGTH: usize = 512;

pub(super) fn load() -> TractResult<Model> {
    let mut proto = ModelProto::decode(MODEL)?;
    if let Some(graph) = proto.graph.as_mut() {
        widen(&mut graph.initializer);
    }
    let input = f32::fact([1, 3, SIDE, SIDE]);
    tract_onnx::onnx()
        .parse(&proto, None)?
        .model
        .with_input_fact(0, input.into())?
        .into_optimized()?
        .into_runnable()
}

/// Turns the half floats into floats, which every processor calculates with.
fn widen(tensors: &mut [TensorProto]) {
    for tensor in tensors {
        if tensor.data_type != DataType::Float16 as i32 {
            continue;
        }
        let halves = tensor.raw_data.as_chunks::<2>().0.iter();
        let floats = halves.map(|b| f16::from_le_bytes(*b).to_f32());
        tensor.raw_data = floats.flat_map(f32::to_le_bytes).collect();
        tensor.data_type = DataType::Float as i32;
    }
}

/// `face` is an aligned picture, RGB.
pub(super) fn embed(model: &Model, face: &[u8]) -> TractResult<Option<Embedding>> {
    if face.len() != SIDE * SIDE * 3 {
        return Ok(None);
    }
    // Red, green, blue, from 0 to 255.
    let input = tract_ndarray::Array4::from_shape_fn((1, 3, SIDE, SIDE), |(_, c, y, x)| {
        f32::from(face[(y * SIDE + x) * 3 + c])
    });
    let outputs = model.run(tvec!(Tensor::from(input).into()))?;
    let values = outputs
        .first()
        .map(|t| t.to_plain_array_view::<f32>())
        .transpose()?;
    Ok(values.and_then(|v| unit(v.iter().copied().collect())))
}

fn unit(mut values: Vec<f32>) -> Option<Embedding> {
    let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    if values.len() != LENGTH || !(norm.is_finite() && norm > 1e-6) {
        return None;
    }
    values.iter_mut().for_each(|v| *v /= norm);
    Some(Embedding(values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_widen_to_floats() {
        let values = [0.0, 1.0, -2.5, 0.000_1];
        let mut tensors = [TensorProto {
            data_type: DataType::Float16 as i32,
            raw_data: values
                .iter()
                .flat_map(|&v| f16::from_f32(v).to_le_bytes())
                .collect(),
            ..Default::default()
        }];
        widen(&mut tensors);
        assert_eq!(tensors[0].data_type, DataType::Float as i32);
        for (bytes, value) in tensors[0].raw_data.as_chunks::<4>().0.iter().zip(values) {
            let wide = f32::from_le_bytes(*bytes);
            assert!((wide - value).abs() < 1e-6);
        }
    }

    #[test]
    fn embeddings_have_unit_length() {
        let Embedding(values) = unit(vec![2.0; LENGTH]).unwrap();
        assert!((values.iter().map(|v| v * v).sum::<f32>() - 1.0).abs() < 1e-5);
        assert!(unit(vec![0.0; LENGTH]).is_none());
    }
}
