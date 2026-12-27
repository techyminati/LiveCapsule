// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The kernel's V4L2 structures and request numbers, written out so that no C
//! headers are needed to build. Laid out as on 64-bit Linux (x86_64, arm64).

use std::mem::size_of;

pub const BUF_TYPE_CAPTURE: u32 = 1;
pub const MEMORY_MMAP: u32 = 1;
pub const FIELD_NONE: u32 = 1;
pub const CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
pub const CAP_STREAMING: u32 = 0x0400_0000;
pub const CAP_DEVICE_CAPS: u32 = 0x8000_0000;
pub const BUF_FLAG_ERROR: u32 = 0x0040;
/// A size or interval is one of a list; anything else is a range.
pub const TYPE_DISCRETE: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Capability {
    pub driver: [u8; 16],
    pub card: [u8; 32],
    pub bus_info: [u8; 32],
    pub version: u32,
    pub capabilities: u32,
    pub device_caps: u32,
    pub reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FmtDesc {
    pub index: u32,
    pub kind: u32,
    pub flags: u32,
    pub description: [u8; 32],
    pub pixelformat: u32,
    pub mbus_code: u32,
    pub reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FrameSizes {
    pub index: u32,
    pub pixel_format: u32,
    pub kind: u32,
    /// Discrete: width, height. A range: min, max and step of each.
    pub size: [u32; 6],
    pub reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FrameIntervals {
    pub index: u32,
    pub pixel_format: u32,
    pub width: u32,
    pub height: u32,
    pub kind: u32,
    /// Seconds as fractions. Discrete: one. A range: shortest, longest, step.
    pub interval: [u32; 6],
    pub reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PixFormat {
    pub width: u32,
    pub height: u32,
    pub pixelformat: u32,
    pub field: u32,
    pub bytesperline: u32,
    pub sizeimage: u32,
    pub colorspace: u32,
    pub private: u32,
    pub flags: u32,
    pub encoding: u32,
    pub quantization: u32,
    pub transfer: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Format {
    pub kind: u32,
    /// The kernel's union holds pointers, which aligns it to 8 bytes.
    pub pad: u32,
    pub pix: PixFormat,
    pub rest: [u8; 152],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StreamParm {
    pub kind: u32,
    pub capability: u32,
    pub capture_mode: u32,
    pub numerator: u32,
    pub denominator: u32,
    pub rest: [u8; 184],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RequestBuffers {
    pub count: u32,
    pub kind: u32,
    pub memory: u32,
    pub capabilities: u32,
    pub flags: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Buffer {
    pub index: u32,
    pub kind: u32,
    pub bytesused: u32,
    pub flags: u32,
    pub field: u32,
    pub pad: u32,
    pub timestamp: [i64; 2],
    pub timecode: [u32; 4],
    pub sequence: u32,
    pub memory: u32,
    /// For mapped buffers, the offset to map: the low half of a union.
    pub offset: u64,
    pub length: u32,
    pub reserved2: u32,
    pub request_fd: u32,
}

const WRITE: u64 = 1;
const READ: u64 = 2;

const fn request(direction: u64, number: u64, size: usize) -> u64 {
    direction << 30 | (size as u64) << 16 | (b'V' as u64) << 8 | number
}

pub const QUERYCAP: u64 = request(READ, 0, size_of::<Capability>());
pub const ENUM_FMT: u64 = request(READ | WRITE, 2, size_of::<FmtDesc>());
pub const S_FMT: u64 = request(READ | WRITE, 5, size_of::<Format>());
pub const REQBUFS: u64 = request(READ | WRITE, 8, size_of::<RequestBuffers>());
pub const QUERYBUF: u64 = request(READ | WRITE, 9, size_of::<Buffer>());
pub const QBUF: u64 = request(READ | WRITE, 15, size_of::<Buffer>());
pub const DQBUF: u64 = request(READ | WRITE, 17, size_of::<Buffer>());
pub const STREAMON: u64 = request(WRITE, 18, size_of::<i32>());
pub const STREAMOFF: u64 = request(WRITE, 19, size_of::<i32>());
pub const S_PARM: u64 = request(READ | WRITE, 22, size_of::<StreamParm>());
pub const ENUM_FRAMESIZES: u64 = request(READ | WRITE, 74, size_of::<FrameSizes>());
pub const ENUM_FRAMEINTERVALS: u64 = request(READ | WRITE, 75, size_of::<FrameIntervals>());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_numbers_match_the_kernel() {
        // The values of VIDIOC_* on x86_64 and arm64.
        assert_eq!(QUERYCAP, 0x8068_5600);
        assert_eq!(ENUM_FMT, 0xc040_5602);
        assert_eq!(S_FMT, 0xc0d0_5605);
        assert_eq!(REQBUFS, 0xc014_5608);
        assert_eq!(QUERYBUF, 0xc058_5609);
        assert_eq!(QBUF, 0xc058_560f);
        assert_eq!(DQBUF, 0xc058_5611);
        assert_eq!(STREAMON, 0x4004_5612);
        assert_eq!(STREAMOFF, 0x4004_5613);
        assert_eq!(S_PARM, 0xc0cc_5616);
        assert_eq!(ENUM_FRAMESIZES, 0xc02c_564a);
        assert_eq!(ENUM_FRAMEINTERVALS, 0xc034_564b);
    }
}
