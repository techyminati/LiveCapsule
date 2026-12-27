# Models

All three run in tract and are built into the program.

## yunet.onnx: finds faces (230 kB, MIT)

YuNet, unchanged.
<https://media.githubusercontent.com/media/opencv/opencv_zoo/main/models/face_detection_yunet/face_detection_yunet_2026may.onnx>
SHA-256 `ebafce4e3c118d6554634be5c27ab333b4c047a9a8c3faf1d7cf93101c22f0f0`

## arcface.onnx: tells faces apart (6.8 MB)

ArcFace, the MobileFaceNet `w600k_mbf` of InsightFace, 512 numbers a face.
<https://github.com/deepinsight/insightface>
Weights as half floats, and its last normalization folded into the layer before.

## face_mesh.tflite: 478 points of a face (2.6 MB, Apache-2.0)

MediaPipe Face Mesh V2, the file `face_landmarks_detector.tflite` unpacked from
<https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task>
(SHA-256 `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff`).
SHA-256 `c7d54204ce0448474c7f3fa9af494787c0965cbdd6f20fc72867e43046bd43d5`

# Test pictures

`tests/faces`, scaled down from NASA portraits in the public domain, by way of
Wikimedia Commons:

- `armstrong_1969.jpg`: <https://commons.wikimedia.org/wiki/File:Neil_Armstrong_pose.jpg>
- `armstrong_1958.jpg`: <https://commons.wikimedia.org/wiki/File:Neil_Armstrong_1958_portrait.jpg>
- `aldrin_1969.jpg`: <https://commons.wikimedia.org/wiki/File:Buzz_Aldrin.jpg>
