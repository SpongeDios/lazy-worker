//! TinyASR from dkaraush/tinyasr (Apache-2.0). Only the library sources for the std feature and their license.
//! A Git dependency would download the model collection as well. Both build scripts use these pins.

macro_rules! source {
    ($path:literal, $size:literal, $hash:literal) => {
        (concat!("tinyasr/", $path), concat!("https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/", $path), $size, $hash)
    };
}

pub const FILES: &[(&str, &str, u64, &str)] = &[
    source!("LICENSE", 11_358, "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"),
    source!("src/compat.rs", 4_132, "614383a0ce7af31c866327faba418dab9911cd3c3124088af0a0e08b625fc3f0"),
    source!("src/context.rs", 23_069, "0532367a667e7239d198368f196b5be100102c4835544988f201de58a89ab531"),
    source!("src/fbank.rs", 6_842, "890d44a9b95c8713578043099470f6eb9c85f06bf65629a12eaba48e6a86b1f0"),
    source!("src/file.rs", 19_786, "5eda0b1b404576e085e2c12d82214f4dd0b97373c0f0c1d6054ef760a1ecc4ad"),
    source!("src/kernels.rs", 286_732, "4d47ec9d2dccd5a5d1a97a9d86f155604392ae9f19b8d9da357fb84e36f6e08b"),
    source!("src/lib.rs", 13_293, "ca2a8fb8882f19071f30cc39184c22e3e5949ce3cd04a2841529a6a7dfaeab08"),
    source!("src/lid/mod.rs", 49_462, "be8a8d08ce817d1617fa7d07f7d119a3efdf839cd8177856f458269746d00934"),
    source!("src/model.rs", 114_293, "ad99b47f7e30680a27dff64a12d36dddd22c01a65fab979826830461de5bac96"),
    source!("src/onnx.rs", 9_121, "0317d82b2f81170f25415414efe17d28d341ffe9150f78d665255a1a03ee0245"),
    source!("src/par.rs", 21_490, "3549556d97823388fa3270cc1620687265a1fd7fafe4bd8b07ff99a20d21c05c"),
    source!("src/pool.rs", 4_407, "9d4519d57b8d08dfcca6f54c05cb25c200ad59b3e8a228733bffa9c4e9926e24"),
    source!("src/session.rs", 32_793, "1a5e2778bfc1f4bb550ed55d8299c759e45f5fadb90a6ef24c5b940d302b3285"),
    source!("src/text.rs", 15_110, "2e4042106043cf88d0353242b1ae67ea4922e1cbea4c97b443ce86d08013f3d2"),
    source!("src/tinypar.rs", 45_375, "0ecdbedf6b90130b2c075ea3daa425decc0f2a87e8d0f306e78a644c487ea694"),
    source!("src/vad.rs", 5_859, "edc328e0feb44cade8e3d4678bd666413e79c427328815f5d825bde184d2a819"),
    source!("src/zapformer.rs", 31_631, "45c60a80cbef8e01ff36adfeca3df5edd9d924c8a241f7d2cc0a51a2526ca984"),
];
