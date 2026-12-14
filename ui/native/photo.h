#pragma once
#include "common.h"
#include <array>
#include <algorithm>
#include <cmath>
#include <memory>

namespace gh {
// Match browser/presets.js. Preserve distinct whites even at a low display peak.
inline float hdr_light(float y, float peak, std::array<int,6> const &steps) {
    const float top=peak*(.2f+.04f*steps[5]);
    const float grey=std::min(.18f*(.5f+.05f*steps[1]),.6f*top);
    const float contrast=.5f+.05f*steps[2];
    if (y<=.18f) {
        const float u=std::pow(y/.18f,contrast);
        return grey*u*(1+(.05f*steps[4]-.5f)*(1-u)*(1-u));
    }
    const float x=(y-.18f)/.82f;
    const float k=std::min(2.2f,.82f*contrast*grey/(.18f*(top-grey)));
    return grey+(top-grey)*x*(k+x*((2.35f-2*k)+x*(k-1.35f)-std::max(0.f,2-2*k)*(1-x)*(1-x)));
}
inline float hdr_chroma(float r,float g,float b,float y,float light,float peak,float gain) {
    return std::min({gain, (peak-light)/std::max(.000001f,std::max({r,g,b})-y),
                     light/std::max(.000001f,y-std::min({r,g,b}))});
}
struct Photo {
    virtual ~Photo() = default;
    virtual bool paint(std::array<int,6> const &steps) noexcept = 0;
};
std::unique_ptr<Photo> make_photo(c::SwapChainPanel const &panel, bool hdr) noexcept;
}
