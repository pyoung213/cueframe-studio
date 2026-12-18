#pragma once
#include <algorithm>
#include <cstdint>
#include <cstring>

struct Size {
    int width, height;
};

inline Size outputSize(Size source) {
    double scale = std::min({1.0, 1920.0 / source.width, 1080.0 / source.height});
    return {std::max(2, int(source.width * scale) & ~1),
            std::max(2, int(source.height * scale) & ~1)};
}

// MF RGB32 uses bottom-up rows. Respect D3D staging padding and clear letterboxing.
inline void fit(const std::uint8_t* source, unsigned pitch, Size input,
                std::uint8_t* output, Size canvas) {
    double scale = std::min(double(canvas.width) / input.width, double(canvas.height) / input.height);
    int width = std::max(1, int(input.width * scale));
    int height = std::max(1, int(input.height * scale));
    int left = (canvas.width - width) / 2, top = (canvas.height - height) / 2;
    std::memset(output, 0, canvas.width * canvas.height * 4);
    for (int y = 0; y < height; ++y) {
        auto row = source + pitch * (y * input.height / height);
        auto destination = output + 4 * ((canvas.height - 1 - top - y) * canvas.width + left);
        if (width == input.width) {
            std::memcpy(destination, row, width * 4);
        } else {
            for (int x = 0; x < width; ++x)
                std::memcpy(destination + 4 * x, row + 4 * (x * input.width / width), 4);
        }
    }
}
