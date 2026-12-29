precision mediump float;
varying vec2 v_texCoord;
varying vec4 v_color;
uniform sampler2D s_tex0;
uniform float a_opacity;
// rgb = colour filter colour, a = strength
uniform vec4 a_filterColor;
// x = colour filter (0 none 1 blend 2 add 3 subtract 4 invert 5 greyscale)
// y = post step (0 none 1 invert colour 2 multiply rgb by a 3 discard pixels whose a is 0)
// z = scale of the vertex colour rgb
uniform vec4 a_modes;
// rgb = screen colour (rgb + s - rgb * s)
uniform vec4 a_screenColor;
void main()
{
  vec4 c = texture2D( s_tex0, v_texCoord );
  int filterMode = int( a_modes.x + 0.5 );
  // Only greyscale applies before the vertex colour
  if( filterMode == 5 ) {
    float v = 0.298912 * c.r + 0.586611 * c.g + 0.114478 * c.b;
    c.rgb = mix( c.rgb, vec3( v ), a_filterColor.a );
  }
  c *= v_color;
  c.rgb *= a_modes.z;
  c.rgb = c.rgb + a_screenColor.rgb - c.rgb * a_screenColor.rgb;
  c.a *= a_opacity;
  if( filterMode == 1 ) {
    c.rgb = mix( c.rgb, a_filterColor.rgb, a_filterColor.a );
  } else if( filterMode == 2 ) {
    c.rgb += a_filterColor.rgb * a_filterColor.a;
  } else if( filterMode == 3 ) {
    c.rgb -= a_filterColor.rgb * a_filterColor.a;
  } else if( filterMode == 4 ) {
    c.rgb = mix( c.rgb, vec3( 1.0 ) - c.rgb, a_filterColor.a );
  }
  int post = int( a_modes.y + 0.5 );
  if( post == 1 ) {
    c.rgb = vec3( 1.0 ) - c.rgb;
  } else if( post == 2 ) {
    c.rgb *= c.a;
  } else if( post == 3 && c.a < 0.0000001 ) {
    discard;
  }
  gl_FragColor = c;
}
