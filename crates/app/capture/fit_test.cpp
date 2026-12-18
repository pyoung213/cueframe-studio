#include "fit.h"
#include <cassert>

int main() {
    auto canvas = outputSize({3840,2160});
    assert(canvas.width == 1920 && canvas.height == 1080);
    std::uint8_t input[24]{};
    input[0] = 1;
    input[4] = 2;
    input[8] = 99;
    input[12] = 3;
    input[16] = 4;
    std::uint8_t output[32]{};
    fit(input,12,{2,2},output,{4,2});
    assert(output[0] == 0 && output[4] == 3 && output[8] == 4 && output[12] == 0);
    assert(output[20] == 1 && output[24] == 2);
    fit(input,12,{2,2},output,{2,4});
    assert(output[0] == 0 && output[8] == 3 && output[16] == 1 && output[24] == 0);
    fit(input,12,{2,2},output,{1,1});
    assert(output[0] == 1);
}
